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
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::sync::mpsc;
use std::thread;

use logforth_append_async::Async;
use logforth_append_async::AsyncBuilder;
use logforth_core::Append;
use logforth_core::Diagnostic;
use logforth_core::Error;
use logforth_core::ErrorSink;
use logforth_core::LoggerBuilder;
use logforth_core::diagnostic::ThreadLocalDiagnostic;
use logforth_core::kv::Visitor;
use logforth_core::record::Record;
use logforth_core::record::RecordBuilder;
use logforth_layout_json::JsonLayout;
use tests_integration::FailingAppender;
use tests_integration::RecordingAppender;
use tests_integration::RecordingErrorSink;

#[test]
fn async_appender_preserves_callsite_context_fans_out_in_order_and_flushes_on_drop() {
    let first_sink = RecordingAppender::with_layout(JsonLayout::new().utc());
    let second_sink = RecordingAppender::default();

    let async_append = AsyncBuilder::new("it-async-fanout")
        .append(first_sink.clone())
        .append(second_sink.clone())
        .build()
        .unwrap();

    let logger = LoggerBuilder::new()
        .dispatch(|d| {
            d.diagnostic(ThreadLocalDiagnostic::new())
                .append(async_append)
        })
        .build();

    {
        let _outer = ThreadLocalDiagnostic::scope([("req_id", "req-1"), ("stage", "ingress")]);
        logforth_core::info!(logger, ["seq" = 1u64], "accepted connection");
        {
            let _inner = ThreadLocalDiagnostic::scope([("stage", "handler")]);
            logforth_core::info!(logger, ["seq" = 2u64], "completed request");
        }
    }

    logger.flush();
    assert_eq!(first_sink.flush_count(), 1);
    assert_eq!(second_sink.flush_count(), 1);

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

    // Dropping `logger` drops `Async`, which must drain queued records and flush inner appenders.
    logforth_core::info!(logger, ["seq" = 3u64], "closing listener");
    drop(logger);

    assert_eq!(
        second_sink.payloads(),
        vec![
            "accepted connection",
            "completed request",
            "closing listener"
        ],
    );
    assert_eq!(first_sink.flush_count(), 2);
    assert_eq!(second_sink.flush_count(), 2);
}

#[derive(Debug)]
struct GatedAppender {
    entered_append_tx: mpsc::Sender<()>,
    append_gate: Arc<Barrier>,
    block_first_append: AtomicBool,
    entered_flush_tx: mpsc::Sender<()>,
    flush_gate: Arc<Barrier>,
    block_flush: AtomicBool,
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

    fn flush(&self) -> Result<(), Error> {
        if self.block_flush.swap(false, Ordering::AcqRel) {
            self.entered_flush_tx.send(()).unwrap();
            self.flush_gate.wait();
        }
        Ok(())
    }
}

#[test]
fn async_appender_blocks_flush_and_sheds_load_under_drop_incoming() {
    let (entered_append_tx, entered_append_rx) = mpsc::channel();
    let (entered_flush_tx, entered_flush_rx) = mpsc::channel();
    let append_gate = Arc::new(Barrier::new(2));
    let flush_gate = Arc::new(Barrier::new(2));
    let seen = Arc::new(Mutex::new(Vec::new()));

    let async_append = Arc::new(
        AsyncBuilder::new("it-async-backpressure")
            .max_buffered_records(NonZeroUsize::new(1).unwrap())
            .overflow_drop_incoming()
            .append(GatedAppender {
                entered_append_tx,
                append_gate: append_gate.clone(),
                block_first_append: AtomicBool::new(true),
                entered_flush_tx,
                flush_gate: flush_gate.clone(),
                block_flush: AtomicBool::new(true),
                seen: seen.clone(),
            })
            .build()
            .unwrap(),
    );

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

    let flush_target = async_append.clone();
    let flush_thread = thread::spawn(move || flush_target.flush());

    // Release record 1 so record 2 drains and the worker reaches the flush barrier.
    append_gate.wait();
    entered_flush_rx.recv().unwrap();
    let finished_before_gate = flush_thread.is_finished();

    flush_gate.wait();
    assert!(!finished_before_gate);
    flush_thread.join().unwrap().unwrap();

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

    fn flush(&self) -> Result<(), Error> {
        panic!("flush panic");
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

#[derive(Debug)]
struct FailingCallsiteDiag;

impl Diagnostic for FailingCallsiteDiag {
    fn visit(&self, _: &mut dyn Visitor) -> Result<(), Error> {
        Err(Error::new("callsite diagnostic failure"))
    }
}

#[test]
fn async_appender_isolates_worker_errors_and_panics_and_surfaces_callsite_diag_errors() {
    let worker_errors = RecordingErrorSink::default();
    let healthy_sink = RecordingAppender::default();

    let async_append = AsyncBuilder::new("it-async-isolation")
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
            &FailingCallsiteDiag,
        )
        .unwrap_err();
    assert_eq!(callsite_err.message(), "callsite diagnostic failure");

    let logger = LoggerBuilder::new()
        .dispatch(|d| d.append(async_append))
        .build();

    logforth_core::info!(logger, "m1");
    logforth_core::info!(logger, "m2");
    logforth_core::info!(logger, "m3");
    logforth_core::info!(logger, "m4");
    logger.flush();

    // All four records still reached the healthy sibling appender and flushed cleanly.
    assert_eq!(healthy_sink.payloads(), vec!["m1", "m2", "m3", "m4"]);
    assert_eq!(healthy_sink.flush_count(), 1);

    // First error (`m1` static panic) triggered the one-shot `ErrorSink` panic without killing
    // the worker; all subsequent append and flush failures were recorded.
    let recorded = worker_errors.errors();
    assert_eq!(
        recorded,
        vec![
            "failed to append record: disk full",
            "failed to append record: appender panicked: owned panic",
            "failed to append record: disk full",
            "failed to append record: appender panicked: non-string panic payload",
            "failed to append record: disk full",
            "failed to append record: disk full",
            "failed to flush appender: appender panicked: flush panic",
            "failed to flush appender: disk full",
        ],
    );
}

#[derive(Debug)]
struct SelfDroppingAppender {
    holder: Arc<Mutex<Option<Arc<Async>>>>,
    flushed_tx: mpsc::Sender<()>,
}

impl Append for SelfDroppingAppender {
    fn append(&self, _: &Record, _: &dyn Diagnostic) -> Result<(), Error> {
        // Drop the final `Arc<Async>` directly on the worker thread.
        drop(self.holder.lock().unwrap().take());
        Ok(())
    }

    fn flush(&self) -> Result<(), Error> {
        let _ = self.flushed_tx.send(());
        Ok(())
    }
}

#[test]
fn async_appender_validates_thread_name_skips_empty_worker_and_handles_reentrant_worker_drop() {
    let nul_err = AsyncBuilder::new("bad\0worker").build().unwrap_err();
    assert_eq!(
        nul_err.message(),
        "async worker thread name must not contain NUL bytes",
    );

    // Appender-less `Async` acts as a no-op without spawning a thread.
    let inert = AsyncBuilder::new("inert-async")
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
    inert.flush().unwrap();

    // Dropping the sole `Arc<Async>` on the worker thread itself must not self-join/deadlock
    // and must still run the final shutdown `flush`. Holding `holder`'s lock across `append`
    // guarantees the worker cannot take the sole `Arc` until the caller releases the guard.
    let holder: Arc<Mutex<Option<Arc<Async>>>> = Arc::new(Mutex::new(None));
    let (flushed_tx, flushed_rx) = mpsc::channel();
    {
        let mut guard = holder.lock().unwrap();
        let reentrant = Arc::new(
            AsyncBuilder::new("it-async-reentrant-drop")
                .append(SelfDroppingAppender {
                    holder: holder.clone(),
                    flushed_tx,
                })
                .build()
                .unwrap(),
        );
        reentrant
            .append(
                &RecordBuilder::new().payload(format_args!("boom")).build(),
                &(),
            )
            .unwrap();
        *guard = Some(reentrant);
    }

    flushed_rx.recv().unwrap();
}
