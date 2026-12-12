// Copyright 2024 FastLabs Developers
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! Composable asynchronous [`Append`] decorator backed by a dedicated worker thread.
//!
//! [`Async`] skips records whose level is disabled by every downstream sink. For other records,
//! it snapshots the [`Record`] and its [`Diagnostic`] context on the calling thread. A single
//! background worker delivers queued records in FIFO order to sinks that enable their level.
//!
//! - **Callsite context preservation**: payload formatting, key-values, and diagnostics are
//!   captured on the calling thread, so thread-local and task-local context is preserved.
//! - **Configurable backpressure**: buffering is unbounded by default, or bounded via
//!   [`AsyncBuilder::max_buffered_records`] with either blocking backpressure
//!   ([`AsyncBuilder::overflow_block`], default) or non-blocking load shedding
//!   ([`AsyncBuilder::overflow_drop_incoming`]).
//! - **Fault isolation**: operational errors and panics inside worker-side appenders are caught and
//!   routed to [`AsyncBuilder::error_sink`] (default: [`StderrErrorSink`]) without terminating the
//!   worker thread.
//! - **Queue draining and shutdown**: [`AsyncGuard::flush`] blocks until every previously queued
//!   record has been processed. Bind the guard to a named variable such as `_guard` in `main`;
//!   dropping it drains pending records and joins the worker, even when
//!   [`Logger`](logforth_core::Logger) handles live in `static` items.
//!
//! # Examples
//!
//! ```
//! use std::num::NonZeroUsize;
//!
//! use logforth_append_async::AsyncBuilder;
//! use logforth_core::LoggerBuilder;
//! use logforth_core::append::Testing;
//!
//! let (async_append, _guard) = AsyncBuilder::new("logforth-async")
//!     .max_buffered_records(NonZeroUsize::new(1024).unwrap())
//!     .overflow_drop_incoming()
//!     .append(Testing::new())
//!     .build()?;
//!
//! let logger = LoggerBuilder::new().append(async_append).build();
//!
//! logforth_core::info!(logger, ["port" = 8080], "server started");
//! # Ok::<(), logforth_core::error::Error>(())
//! ```

#![cfg_attr(docsrs, feature(doc_cfg))]
#![deny(missing_docs)]

use std::any::Any;
use std::num::NonZeroUsize;
use std::panic::AssertUnwindSafe;
use std::panic::catch_unwind;
use std::sync::Arc;
use std::sync::PoisonError;
use std::sync::RwLock;
use std::sync::mpsc;
use std::thread;
use std::thread::JoinHandle;

use logforth_core::append::Append;
use logforth_core::diagnostic::Diagnostic;
use logforth_core::error::Error;
use logforth_core::error::ErrorSink;
use logforth_core::error::StderrErrorSink;
use logforth_core::kv;
use logforth_core::record::LevelMask;
use logforth_core::record::Record;
use logforth_core::record::RecordOwned;

/// An asynchronous [`Append`] decorator that delivers records on a background worker thread.
///
/// Construct an instance with [`AsyncBuilder`].
///
/// # Flushing and Shutdown
///
/// [`AsyncGuard::flush`] waits for the worker to process all previously queued records.
/// Dropping the associated [`AsyncGuard`] closes intake on all clones that share its worker.
/// Subsequent appends at enabled levels return an error. Shutdown waits for the worker to process
/// every accepted record except those shed by [`AsyncBuilder::overflow_drop_incoming`].
///
/// # Examples
///
/// ```
/// use logforth_append_async::AsyncBuilder;
/// use logforth_core::append::Stderr;
///
/// let (async_append, _guard) = AsyncBuilder::new("logforth-async-append")
///     .max_buffered_records(std::num::NonZeroUsize::new(1024).unwrap())
///     .overflow_block()
///     .append(Stderr::new())
///     .build()?;
/// # Ok::<(), logforth_core::error::Error>(())
/// ```
#[derive(Clone, Debug)]
pub struct Async {
    level_mask: LevelMask,
    intake: Arc<Intake>,
}

impl Append for Async {
    fn level_mask(&self) -> LevelMask {
        self.level_mask
    }

    fn append(&self, record: &Record, diags: &dyn Diagnostic) -> Result<(), Error> {
        if !self.level_mask.contains(record.level()) {
            return Ok(());
        }

        let mut entries = Vec::new();
        diags.visit(&mut |key: kv::KeyView, value: kv::ValueView| {
            entries.push((key.to_owned(), value.to_owned()));
            Ok(())
        })?;

        let task = Task::Log(Box::new(LogTask {
            record: record.to_owned(),
            diags: OwnedDiagnostic(entries),
        }));
        self.intake.send_log(task)
    }
}

/// Owns the async worker's lifetime. Dropping the guard closes intake, then waits for the
/// worker to drain all queued records and exit.
#[must_use = "dropping the guard immediately shuts down the async worker"]
#[derive(Debug)]
pub struct AsyncGuard {
    intake: Arc<Intake>,
    handle: Option<JoinHandle<()>>,
}

impl AsyncGuard {
    /// Waits until all previously queued records have been processed by the worker.
    ///
    /// # Errors
    ///
    /// Returns an error if the channel is closed or the worker exits before acknowledging the
    /// flush.
    pub fn flush(&self) -> Result<(), Error> {
        let (done, done_rx) = mpsc::sync_channel(1);
        self.intake.send_flush(done)?;
        done_rx
            .recv()
            .map_err(|_| Error::new("async worker exited before completing flush"))
    }
}

impl Drop for AsyncGuard {
    fn drop(&mut self) {
        self.intake.close();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// Builder for configuring and spawning an [`Async`] appender.
#[derive(Debug)]
pub struct AsyncBuilder {
    thread_name: String,
    appends: Vec<Box<dyn Append>>,
    max_buffered_records: Option<NonZeroUsize>,
    error_sink: Box<dyn ErrorSink>,
    overflow: Overflow,
}

impl AsyncBuilder {
    /// Creates a new [`AsyncBuilder`] whose worker thread will be named `thread_name`.
    ///
    /// By default, buffering is unbounded, overflow policy is [`AsyncBuilder::overflow_block`], and
    /// worker errors route to [`StderrErrorSink`].
    pub fn new(thread_name: impl Into<String>) -> AsyncBuilder {
        AsyncBuilder {
            thread_name: thread_name.into(),
            appends: Vec::new(),
            max_buffered_records: None,
            error_sink: Box::new(StderrErrorSink::new()),
            overflow: Overflow::Block,
        }
    }

    /// Sets the maximum number of pending records buffered in memory before backpressure applies.
    ///
    /// When omitted, buffering is unbounded. Combine with [`AsyncBuilder::overflow_block`] (the
    /// default) or [`AsyncBuilder::overflow_drop_incoming`] to control behavior when `n` records
    /// are already buffered.
    pub fn max_buffered_records(mut self, n: NonZeroUsize) -> Self {
        self.max_buffered_records = Some(n);
        self
    }

    /// Configures [`Append::append`] to block the calling thread when the record buffer is full
    /// (default).
    ///
    /// Has no effect when [`AsyncBuilder::max_buffered_records`] is not set.
    pub fn overflow_block(mut self) -> Self {
        self.overflow = Overflow::Block;
        self
    }

    /// Configures [`Append::append`] to drop incoming records without error when the record buffer
    /// is full.
    ///
    /// [`AsyncGuard::flush`] still waits for the worker to process all previously queued records.
    /// This policy has no effect when [`AsyncBuilder::max_buffered_records`] is not set.
    pub fn overflow_drop_incoming(mut self) -> Self {
        self.overflow = Overflow::DropIncoming;
        self
    }

    /// Configures the [`ErrorSink`] that receives errors and caught panics from inner appenders on
    /// the worker thread.
    ///
    /// Defaults to [`StderrErrorSink`].
    pub fn error_sink(mut self, error_sink: impl ErrorSink) -> Self {
        self.error_sink = Box::new(error_sink);
        self
    }

    /// Registers a downstream [`Append`] executed sequentially on the worker thread.
    pub fn append(mut self, append: impl Append) -> Self {
        self.appends.push(Box::new(append));
        self
    }

    /// Builds a cloneable appender and the guard that shuts down its worker.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] if `thread_name` contains a NUL (`\0`) byte, if no inner appenders
    /// were registered via [`AsyncBuilder::append`], or if spawning the OS worker thread fails.
    pub fn build(self) -> Result<(Async, AsyncGuard), Error> {
        let Self {
            thread_name,
            appends,
            max_buffered_records,
            error_sink,
            overflow,
        } = self;

        if thread_name.contains('\0') {
            return Err(Error::new(
                "async worker thread name must not contain NUL bytes",
            ));
        }

        if appends.is_empty() {
            return Err(Error::new(
                "async appender requires at least one inner appender",
            ));
        }

        let mut level_mask = LevelMask::EMPTY;
        let mut worker_appends = Vec::with_capacity(appends.len());
        for append in appends {
            let mask = append.level_mask();
            level_mask |= mask;
            worker_appends.push(WorkerAppend {
                level_mask: mask,
                append,
            });
        }

        let (sender, receiver) = match (max_buffered_records, overflow) {
            (None, _) => {
                let (tx, rx) = mpsc::channel();
                (TaskSender::Unbounded(tx), rx)
            }
            (Some(cap), Overflow::Block) => {
                let (tx, rx) = mpsc::sync_channel(cap.get());
                (TaskSender::BoundedBlock(tx), rx)
            }
            (Some(cap), Overflow::DropIncoming) => {
                let (tx, rx) = mpsc::sync_channel(cap.get());
                (TaskSender::BoundedDrop(tx), rx)
            }
        };

        let handle = thread::Builder::new()
            .name(thread_name)
            .spawn(move || run_worker(receiver, worker_appends, error_sink))
            .map_err(|err| Error::new("failed to spawn async worker thread").with_source(err))?;

        let intake = Arc::new(Intake::new(sender));
        Ok((
            Async {
                level_mask,
                intake: intake.clone(),
            },
            AsyncGuard {
                intake,
                handle: Some(handle),
            },
        ))
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
enum Overflow {
    Block,
    DropIncoming,
}

#[derive(Debug)]
struct Intake {
    sender: RwLock<Option<TaskSender>>,
}

impl Intake {
    fn new(sender: TaskSender) -> Self {
        Self {
            sender: RwLock::new(Some(sender)),
        }
    }

    fn send_log(&self, task: Task) -> Result<(), Error> {
        let guard = self.sender.read().unwrap_or_else(PoisonError::into_inner);
        match guard.as_ref() {
            Some(tx) => tx.send_log(task),
            None => Err(Error::new("async appender has shut down")),
        }
    }

    fn send_flush(&self, done: mpsc::SyncSender<()>) -> Result<(), Error> {
        let guard = self.sender.read().unwrap_or_else(PoisonError::into_inner);
        let tx = guard
            .as_ref()
            .ok_or_else(|| Error::new("async appender has shut down"))?;
        tx.send_blocking(Task::Flush { done })
            .map_err(|_| Error::new("async appender has shut down"))
    }

    fn close(&self) {
        drop(
            self.sender
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .take(),
        );
    }
}

#[derive(Debug)]
enum TaskSender {
    Unbounded(mpsc::Sender<Task>),
    BoundedBlock(mpsc::SyncSender<Task>),
    BoundedDrop(mpsc::SyncSender<Task>),
}

impl TaskSender {
    fn send_log(&self, task: Task) -> Result<(), Error> {
        let disconnected = || Error::new("async appender has shut down");
        match self {
            Self::Unbounded(tx) => tx.send(task).map_err(|_| disconnected()),
            Self::BoundedBlock(tx) => tx.send(task).map_err(|_| disconnected()),
            Self::BoundedDrop(tx) => match tx.try_send(task) {
                Ok(()) | Err(mpsc::TrySendError::Full(_)) => Ok(()),
                Err(mpsc::TrySendError::Disconnected(_)) => Err(disconnected()),
            },
        }
    }

    fn send_blocking(&self, task: Task) -> Result<(), mpsc::SendError<Task>> {
        match self {
            Self::Unbounded(tx) => tx.send(task),
            Self::BoundedBlock(tx) | Self::BoundedDrop(tx) => tx.send(task),
        }
    }
}

#[derive(Debug)]
struct LogTask {
    record: RecordOwned,
    diags: OwnedDiagnostic,
}

#[derive(Debug)]
enum Task {
    Log(Box<LogTask>),
    Flush { done: mpsc::SyncSender<()> },
}

#[derive(Debug)]
struct OwnedDiagnostic(Vec<(kv::KeyOwned, kv::ValueOwned)>);

impl Diagnostic for OwnedDiagnostic {
    fn visit(&self, visitor: &mut dyn kv::Visitor) -> Result<(), Error> {
        for (key, value) in &self.0 {
            visitor.visit(key.view(), value.view())?;
        }
        Ok(())
    }
}

struct WorkerAppend {
    level_mask: LevelMask,
    append: Box<dyn Append>,
}

fn run_worker(
    receiver: mpsc::Receiver<Task>,
    appends: Vec<WorkerAppend>,
    error_sink: Box<dyn ErrorSink>,
) {
    while let Ok(task) = receiver.recv() {
        match task {
            Task::Log(log_task) => {
                let LogTask { record, diags } = *log_task;
                record.with(|record| {
                    for entry in &appends {
                        if !entry.level_mask.contains(record.level()) {
                            continue;
                        }
                        if let Err(err) = catch_panic(|| entry.append.append(&record, &diags)) {
                            let err = Error::new("failed to append record").with_source(err);
                            error_sink.sink(&err);
                        }
                    }
                });
            }
            Task::Flush { done } => {
                let _ = done.send(());
            }
        }
    }
}

fn catch_panic(f: impl FnOnce() -> Result<(), Error>) -> Result<(), Error> {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|payload| Err(panic_error(payload)))
}

fn panic_error(payload: Box<dyn Any + Send>) -> Error {
    let msg = payload
        .downcast_ref::<&'static str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("non-string panic payload");
    Error::new(format!("appender panicked: {msg}"))
}
