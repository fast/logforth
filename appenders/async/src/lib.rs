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
//! [`Async`] (constructed via [`AsyncBuilder`]) decouples log producers from slow or blocking
//! downstream sinks by snapshotting each [`Record`] and its [`Diagnostic`] context on the calling
//! thread and delivering them in FIFO order on a single background worker thread:
//! - **Callsite context preservation**: payload formatting, structured [`Record::key_values`]
//!   cloning, and [`Diagnostic`] traversal happen before enqueueing so thread-local and task-local
//!   diagnostics reflect the emitting callsite and user formatting runs outside downstream I/O
//!   locks.
//! - **Configurable backpressure**: buffering is unbounded by default, or bounded via
//!   [`AsyncBuilder::max_buffered_records`] with either blocking backpressure
//!   ([`AsyncBuilder::overflow_block`], default) or non-blocking load shedding
//!   ([`AsyncBuilder::overflow_drop_incoming`]).
//! - **Fault isolation**: operational errors and panics inside worker-side appenders are caught and
//!   routed to [`AsyncBuilder::error_sink`] (default: [`StderrErrorSink`]) without terminating the
//!   worker thread.
//! - **Ordered flushing and shutdown**: [`Append::flush`] waits for all queued records ahead of it
//!   to be written and flushed; dropping [`Async`] drains remaining queued records, flushes all
//!   inner appenders, and joins the worker thread. Because Rust does not run destructors on
//!   `static` items at process exit, call `flush()` explicitly before shutdown when [`Async`] lives
//!   in a `static` logger.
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
//! let async_append = AsyncBuilder::new("logforth-async")
//!     .max_buffered_records(NonZeroUsize::new(1024).unwrap())
//!     .overflow_drop_incoming()
//!     .append(Testing::new())
//!     .build()?;
//!
//! let logger = LoggerBuilder::new()
//!     .dispatch(|d| d.append(async_append))
//!     .build();
//!
//! logforth_core::info!(logger, ["port" = 8080], "server started");
//! logger.flush();
//! # Ok::<(), logforth_core::Error>(())
//! ```

#![cfg_attr(docsrs, feature(doc_cfg))]
#![deny(missing_docs)]

use std::any::Any;
use std::num::NonZeroUsize;
use std::panic::AssertUnwindSafe;
use std::panic::catch_unwind;
use std::sync::mpsc;
use std::thread;
use std::thread::JoinHandle;

use logforth_core::Append;
use logforth_core::Diagnostic;
use logforth_core::Error;
use logforth_core::ErrorSink;
use logforth_core::error::StderrErrorSink;
use logforth_core::kv;
use logforth_core::record::Record;
use logforth_core::record::RecordOwned;

/// An asynchronous [`Append`] decorator that dispatches records on a background worker thread.
///
/// Construct an instance with [`AsyncBuilder`].
///
/// # Flushing and Shutdown
///
/// [`Append::flush`] enqueues a barrier and blocks until all previously queued records have been
/// appended and every inner appender has been flushed. Dropping [`Async`] closes the queue, drains
/// all pending records, flushes every inner appender, and joins the worker thread (unless dropped
/// on the worker thread itself).
///
/// Because Rust does not run [`Drop`] on `static` items at process exit, applications storing a
/// [`Logger`][logforth_core::Logger] in a `static` should call `flush()` before exiting so buffered
/// records are not lost.
///
/// # Examples
///
/// ```
/// use logforth_append_async::AsyncBuilder;
/// use logforth_core::append::Stderr;
///
/// let async_append = AsyncBuilder::new("logforth-async-append")
///     .overflow_drop_incoming()
///     .append(Stderr::new())
///     .build()?;
/// # Ok::<(), logforth_core::Error>(())
/// ```
#[derive(Debug)]
pub struct Async {
    sender: Option<TaskSender>,
    handle: Option<JoinHandle<()>>,
}

impl Append for Async {
    fn append(&self, record: &Record, diags: &dyn Diagnostic) -> Result<(), Error> {
        let Some(sender) = &self.sender else {
            return Ok(());
        };

        let mut entries = Vec::new();
        diags.visit(&mut |key: kv::KeyView, value: kv::ValueView| {
            entries.push((key.to_owned(), value.to_owned()));
            Ok(())
        })?;

        let task = Task::Log(Box::new(LogTask {
            record: record.to_owned(),
            diags: OwnedDiagnostic(entries),
        }));
        sender.send_log(task)
    }

    fn flush(&self) -> Result<(), Error> {
        let Some(sender) = &self.sender else {
            return Ok(());
        };

        let (done_tx, done_rx) = mpsc::sync_channel(1);

        sender
            .send_blocking(Task::Flush { done: done_tx })
            .map_err(|_| Error::new("failed to send flush task to async appender"))?;

        done_rx
            .recv()
            .map_err(|err| Error::new("worker exited before completing flush").with_source(err))
    }
}

impl Drop for Async {
    fn drop(&mut self) {
        drop(self.sender.take());
        if let Some(handle) = self.handle.take()
            && handle.thread().id() != thread::current().id()
        {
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
    /// [`Append::flush`] still blocks until space is available and all previously buffered records
    /// have been processed. Has no effect when [`AsyncBuilder::max_buffered_records`] is not set.
    pub fn overflow_drop_incoming(mut self) -> Self {
        self.overflow = Overflow::DropIncoming;
        self
    }

    /// Configures the [`ErrorSink`] that receives errors and caught panics from inner appenders on
    /// the worker thread.
    ///
    /// Defaults to [`StderrErrorSink`].
    pub fn error_sink(mut self, error_sink: impl Into<Box<dyn ErrorSink>>) -> Self {
        self.error_sink = error_sink.into();
        self
    }

    /// Registers a downstream [`Append`] executed sequentially on the worker thread.
    pub fn append(mut self, append: impl Into<Box<dyn Append>>) -> Self {
        self.appends.push(append.into());
        self
    }

    /// Validates configuration and spawns the background worker thread.
    ///
    /// If no inner appenders were registered via [`AsyncBuilder::append`], returns an inert
    /// [`Async`] instance without spawning a thread.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] if `thread_name` contains a NUL (`\0`) byte or if spawning the OS
    /// worker thread fails.
    pub fn build(self) -> Result<Async, Error> {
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
            return Ok(Async {
                sender: None,
                handle: None,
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
            .spawn(move || run_worker(receiver, appends, error_sink))
            .map_err(|err| Error::new("failed to spawn async worker thread").with_source(err))?;

        Ok(Async {
            sender: Some(sender),
            handle: Some(handle),
        })
    }
}

#[derive(Copy, Clone, Eq, PartialEq, Hash, Debug)]
enum Overflow {
    Block,
    DropIncoming,
}

#[derive(Debug)]
enum TaskSender {
    Unbounded(mpsc::Sender<Task>),
    BoundedBlock(mpsc::SyncSender<Task>),
    BoundedDrop(mpsc::SyncSender<Task>),
}

impl TaskSender {
    fn send_log(&self, task: Task) -> Result<(), Error> {
        let disconnected = || Error::new("failed to send log task to async appender");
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

fn sink_error(error_sink: &dyn ErrorSink, err: &Error) {
    let _ = catch_unwind(AssertUnwindSafe(|| error_sink.sink(err)));
}

fn flush_appends(appends: &[Box<dyn Append>], error_sink: &dyn ErrorSink) {
    for append in appends {
        if let Err(err) = catch_panic(|| append.flush()) {
            let err = Error::new("failed to flush appender").with_source(err);
            sink_error(error_sink, &err);
        }
    }
}

fn run_worker(
    receiver: mpsc::Receiver<Task>,
    appends: Vec<Box<dyn Append>>,
    error_sink: Box<dyn ErrorSink>,
) {
    while let Ok(task) = receiver.recv() {
        match task {
            Task::Log(log_task) => {
                let LogTask { record, diags } = *log_task;
                record.with(|record| {
                    for append in &appends {
                        if let Err(err) = catch_panic(|| append.append(&record, &diags)) {
                            let err = Error::new("failed to append record").with_source(err);
                            sink_error(&*error_sink, &err);
                        }
                    }
                });
            }
            Task::Flush { done } => {
                flush_appends(&appends, &*error_sink);
                let _ = done.send(());
            }
        }
    }
    flush_appends(&appends, &*error_sink);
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
