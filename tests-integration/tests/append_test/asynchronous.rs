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

use std::num::NonZeroUsize;
use std::panic::panic_any;
use std::sync::Arc;
use std::sync::Barrier;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::thread;

use logforth::Logger;
use logforth::LoggerBuilder;
use logforth::append::Append;
use logforth::append::asynchronous::AsyncBuilder;
use logforth::append::asynchronous::AsyncGuard;
use logforth::diagnostic::Diagnostic;
use logforth::diagnostic::ThreadLocalDiagnostic;
use logforth::error::Error;
use logforth::error::ErrorSink;
use logforth::layout::json::JsonLayout;
use logforth::record::Record;
use logforth::record::RecordBuilder;
use tests_integration::FailingAppender;
use tests_integration::FailingDiagnostic;
use tests_integration::RecordingAppender;
use tests_integration::RecordingErrorSink;

#[test]
fn async_appender_preserves_callsite_context_fans_out_in_order_and_flushes_on_drop() {
    let first_sink = RecordingAppender::with_layout(JsonLayout::new().utc());
    let second_sink = RecordingAppender::default();

    let (async_append, guard) = AsyncBuilder::new("it-async-fanout")
        .append(first_sink.clone())
        .append(second_sink.clone())
        .build()
        .unwrap();

    static LOGGER: OnceLock<Logger> = OnceLock::new();
    let logger = LOGGER.get_or_init(|| {
        LoggerBuilder::new()
            .dispatch(|d| {
                d.diagnostic(ThreadLocalDiagnostic::new())
                    .append(async_append)
            })
            .build()
    });

    {
        let _outer = ThreadLocalDiagnostic::scope([("req_id", "req-1"), ("stage", "ingress")]);
        logforth::info!(logger, ["seq" = 1u64], "accepted connection");
        {
            let _inner = ThreadLocalDiagnostic::scope([("stage", "handler")]);
            logforth::info!(logger, ["seq" = 2u64], "completed request");
        }
    }

    guard.flush().unwrap();

    let events = first_sink.events();
    assert_eq!(events.len(), 2);
    assert_eq!(
        events[0].diagnostics,
        vec![
            ("req_id".to_owned(), "req-1".to_owned()),
            ("stage".to_owned(), "ingress".to_owned()),
        ],
    );
    assert_eq!(
        events[1].diagnostics,
        vec![
            ("req_id".to_owned(), "req-1".to_owned()),
            ("stage".to_owned(), "handler".to_owned()),
        ],
    );
    assert_eq!(
        second_sink.payloads(),
        vec!["accepted connection", "completed request"],
    );

    logforth::info!(logger, ["seq" = 3u64], "closing listener");
    drop(guard);

    assert_eq!(
        second_sink.payloads(),
        vec![
            "accepted connection",
            "completed request",
            "closing listener"
        ],
    );
}

#[derive(Debug)]
struct GatedAppender {
    entered_append_tx: mpsc::Sender<()>,
    append_gate: Arc<Barrier>,
    block_first_append: AtomicBool,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Append for GatedAppender {
    fn append(&self, record: &Record, _: &dyn Diagnostic) -> Result<(), Error> {
        if self.block_first_append.swap(false, Ordering::AcqRel) {
            self.entered_append_tx.send(()).unwrap();
            self.append_gate.wait();
        }
        self.seen.lock().unwrap().push(record.payload().to_string());
        Ok(())
    }
}

#[test]
fn async_appender_blocks_flush_and_sheds_load_under_drop_incoming() {
    let (entered_append_tx, entered_append_rx) = mpsc::channel();
    let append_gate = Arc::new(Barrier::new(2));
    let seen = Arc::new(Mutex::new(Vec::new()));

    let (async_append, guard) = AsyncBuilder::new("it-async-backpressure")
        .max_buffered_records(NonZeroUsize::new(1).unwrap())
        .overflow_drop_incoming()
        .append(GatedAppender {
            entered_append_tx,
            append_gate: append_gate.clone(),
            block_first_append: AtomicBool::new(true),
            seen: seen.clone(),
        })
        .build()
        .unwrap();

    let emit = |msg: &'static str| {
        async_append
            .append(
                &RecordBuilder::new().payload(format_args!("{msg}")).build(),
                &(),
            )
            .unwrap();
    };

    // Record 1 enters `GatedAppender::append`, freeing the single bounded queue slot.
    emit("first");
    entered_append_rx.recv().unwrap();

    // Record 2 fills the 1-slot queue; record 3 overflows and is dropped without error.
    emit("second");
    emit("dropped");

    let started = Barrier::new(2);
    thread::scope(|scope| {
        let flush_thread = scope.spawn(|| {
            started.wait();
            guard.flush().unwrap();
        });
        started.wait();
        assert!(!flush_thread.is_finished());
        append_gate.wait();
        flush_thread.join().unwrap();
    });

    assert_eq!(*seen.lock().unwrap(), vec!["first", "second"]);
}

#[derive(Debug)]
struct PanickingAppender {
    append_step: AtomicUsize,
}

impl Append for PanickingAppender {
    fn append(&self, _: &Record, _: &dyn Diagnostic) -> Result<(), Error> {
        match self.append_step.fetch_add(1, Ordering::Relaxed) {
            0 => panic!("static panic"),
            1 => panic!("{}", String::from("owned panic")),
            2 => panic_any(404u32),
            _ => Ok(()),
        }
    }
}

#[derive(Debug)]
struct PanickingOnceErrorSink {
    panicked_once: AtomicBool,
    inner: RecordingErrorSink,
}

impl ErrorSink for PanickingOnceErrorSink {
    fn sink(&self, err: &Error) {
        if !self.panicked_once.swap(true, Ordering::AcqRel) {
            panic!("error sink panic");
        }
        self.inner.sink(err);
    }
}

#[test]
fn async_appender_isolates_worker_errors_and_panics_and_surfaces_callsite_diag_errors() {
    let worker_errors = RecordingErrorSink::default();
    let healthy_sink = RecordingAppender::default();

    let (async_append, guard) = AsyncBuilder::new("it-async-isolation")
        .error_sink(PanickingOnceErrorSink {
            panicked_once: AtomicBool::new(false),
            inner: worker_errors.clone(),
        })
        .append(PanickingAppender {
            append_step: AtomicUsize::new(0),
        })
        .append(FailingAppender::new("disk full"))
        .append(healthy_sink.clone())
        .build()
        .unwrap();

    // Callsite diagnostic errors happen synchronously before enqueueing.
    let callsite_err = async_append
        .append(
            &RecordBuilder::new().payload(format_args!("skip")).build(),
            &FailingDiagnostic::new("callsite diagnostic failure"),
        )
        .unwrap_err();
    assert_eq!(callsite_err.message(), "callsite diagnostic failure");

    let logger = LoggerBuilder::new()
        .dispatch(|d| d.append(async_append))
        .build();

    logforth::info!(logger, "m1");
    logforth::info!(logger, "m2");
    logforth::info!(logger, "m3");
    logforth::info!(logger, "m4");
    guard.flush().unwrap();

    // All four records still reached the healthy sibling appender.
    assert_eq!(healthy_sink.payloads(), vec!["m1", "m2", "m3", "m4"]);

    // First error (`m1` static panic) triggered the one-shot `ErrorSink` panic without killing
    // the worker; all subsequent append failures were recorded.
    assert_eq!(worker_errors.errors().len(), 6);
}

#[derive(Debug)]
struct SelfDroppingAppender {
    holder: Arc<Mutex<Option<AsyncGuard>>>,
    done_tx: mpsc::Sender<()>,
}

impl Append for SelfDroppingAppender {
    fn append(&self, _: &Record, _: &dyn Diagnostic) -> Result<(), Error> {
        let mut holder = self.holder.lock().unwrap();
        if let Some(guard) = holder.as_ref() {
            assert!(guard.flush().is_err());
        }
        drop(holder.take());
        Ok(())
    }
}

impl Drop for SelfDroppingAppender {
    fn drop(&mut self) {
        let _ = self.done_tx.send(());
    }
}

#[test]
fn async_appender_validates_thread_name_skips_empty_worker_and_handles_reentrant_worker_drop() {
    assert!(AsyncBuilder::new("bad\0worker").build().is_err());

    // Appender-less `Async` acts as a no-op without spawning a thread.
    let (inert, inert_guard) = AsyncBuilder::new("inert-async")
        .overflow_block()
        .build()
        .unwrap();
    inert
        .append(
            &RecordBuilder::new()
                .payload(format_args!("ignored"))
                .build(),
            &(),
        )
        .unwrap();
    inert_guard.flush().unwrap();

    let holder = Arc::new(Mutex::new(None));
    let (done_tx, done_rx) = mpsc::channel();
    let sink = RecordingAppender::default();
    let (reentrant, guard) = AsyncBuilder::new("it-async-reentrant-drop")
        .max_buffered_records(NonZeroUsize::new(1).unwrap())
        .append(sink.clone())
        .append(SelfDroppingAppender {
            holder: holder.clone(),
            done_tx,
        })
        .build()
        .unwrap();
    // Hold the guard in place until the worker takes the first record and the queue is full.
    {
        let mut slot = holder.lock().unwrap();
        *slot = Some(guard);
        for msg in ["first", "queued"] {
            reentrant
                .append(
                    &RecordBuilder::new().payload(format_args!("{msg}")).build(),
                    &(),
                )
                .unwrap();
        }
    }
    done_rx.recv().unwrap();
    assert_eq!(sink.payloads(), ["first", "queued"]);
    assert!(
        reentrant
            .append(&RecordBuilder::new().build(), &())
            .is_err()
    );
}
