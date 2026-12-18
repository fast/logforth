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
use logforth::append::Filtered;
use logforth::append::asynchronous::Async;
use logforth::append::asynchronous::AsyncBuilder;
use logforth::context::Context;
use logforth::context::ThreadLocalContext;
use logforth::error::Error;
use logforth::filter::LevelFilter;
use logforth::record::Level;
use logforth::record::LevelMask;
use logforth::record::Message;
use logforth::record::Record;
use logforth::record::RecordBuilder;
use tests_integration::FailingAppender;
use tests_integration::FailingContext;
use tests_integration::RecordingAppender;
use tests_integration::RecordingErrorSink;

#[test]
fn async_appender_preserves_callsite_context_fans_out_in_order_and_flushes_on_drop() {
    let first_sink = RecordingAppender::default();
    let second_sink = RecordingAppender::default();

    let (async_append, guard) = AsyncBuilder::new("it-async-fanout")
        .append(first_sink.clone())
        .append(second_sink.clone())
        .build()
        .unwrap();

    static LOGGER: OnceLock<Logger> = OnceLock::new();
    let logger = LOGGER.get_or_init(|| {
        LoggerBuilder::new()
            .context(ThreadLocalContext::new())
            .append(async_append)
            .build()
    });

    {
        let _outer = ThreadLocalContext::scope([("req_id", "req-1"), ("stage", "ingress")]);
        logforth::info!(logger, ["seq" = 1u64], "accepted connection");
        {
            let _inner = ThreadLocalContext::scope([("stage", "handler")]);
            logforth::info!(logger, ["seq" = 2u64], "completed request");
        }
    }

    guard.flush().unwrap();

    let events = first_sink.events();
    assert_eq!(events.len(), 2);
    assert_eq!(
        events[0]
            .record
            .as_record()
            .message()
            .and_then(Message::to_static_str),
        Some("accepted connection")
    );
    assert_eq!(
        events[0].context,
        vec![
            ("req_id".to_owned(), "req-1".to_owned()),
            ("stage".to_owned(), "ingress".to_owned()),
        ],
    );
    assert_eq!(
        events[1].context,
        vec![
            ("req_id".to_owned(), "req-1".to_owned()),
            ("stage".to_owned(), "handler".to_owned()),
        ],
    );
    assert_eq!(
        second_sink.messages(),
        vec!["accepted connection", "completed request"],
    );

    logforth::info!(logger, ["seq" = 3u64], "closing listener");
    drop(guard);

    assert_eq!(
        second_sink.messages(),
        vec![
            "accepted connection",
            "completed request",
            "closing listener"
        ],
    );
}

#[test]
fn async_mask_prunes_before_enqueue_and_before_each_worker_append() {
    // Detect an unwanted call even if the wrapped appender would silently discard it.
    #[derive(Debug)]
    struct CheckMask<A>(A);

    impl<A: Append> Append for CheckMask<A> {
        fn level_mask(&self) -> LevelMask {
            self.0.level_mask()
        }

        fn append(&self, record: &Record, ctx: &dyn Context) -> Result<(), Error> {
            if !self.level_mask().contains(record.level()) {
                return Err(Error::new("appender called for excluded level"));
            }
            self.0.append(record, ctx)
        }
    }

    let warnings = RecordingAppender::default();
    let info = RecordingAppender::default();
    let sync = RecordingAppender::default();
    let errors = RecordingErrorSink::default();
    let warn_filter = LevelFilter::MoreSevereEqual(Level::Warn);
    let (async_append, guard) = AsyncBuilder::new("it-async-mask")
        .error_sink(errors.clone())
        .append(CheckMask(
            Filtered::new(warnings.clone()).filter(warn_filter),
        ))
        .append(CheckMask(
            Filtered::new(info.clone()).filter(LevelFilter::Equal(Level::Info)),
        ))
        .build()
        .unwrap();
    for level in Level::ALL {
        assert_eq!(
            async_append.level_mask().contains(level),
            warn_filter.test(level) || level == Level::Info
        );
    }
    async_append
        .append(
            &RecordBuilder::now().level(Level::Debug).build(),
            &FailingContext::new("unexpected snapshot"),
        )
        .unwrap();
    let logger = LoggerBuilder::new()
        .error_sink(errors.clone())
        .append(CheckMask(async_append))
        .append(Filtered::new(sync.clone()).filter(LevelFilter::MoreSevereEqual(Level::Debug)))
        .build();
    logforth::debug!(logger, "debug");
    logforth::info!(logger, "info");
    logforth::warn!(logger, "warn");
    guard.flush().unwrap();

    assert_eq!(sync.messages(), ["debug", "info", "warn"]);
    assert_eq!(warnings.messages(), ["warn"]);
    assert_eq!(info.messages(), ["info"]);
    assert!(errors.errors().is_empty());
}

#[derive(Debug)]
struct GatedAppender {
    entered_append_tx: mpsc::Sender<()>,
    append_gate: Arc<Barrier>,
    block_first_append: AtomicBool,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Append for GatedAppender {
    fn append(&self, record: &Record, _: &dyn Context) -> Result<(), Error> {
        if self.block_first_append.swap(false, Ordering::AcqRel) {
            self.entered_append_tx.send(()).unwrap();
            self.append_gate.wait();
        }
        self.seen
            .lock()
            .unwrap()
            .push(record.message().unwrap().to_string());
        Ok(())
    }
}

#[test]
fn async_appender_drains_all_accepted_records_during_concurrent_shutdown() {
    let sink = RecordingAppender::default();
    let (appender, guard) = AsyncBuilder::new("it-async-shutdown")
        .append(sink.clone())
        .build()
        .unwrap();
    let start = Barrier::new(5);
    let mut accepted = thread::scope(|scope| {
        let mut producers = Vec::new();
        for tid in 0..4 {
            let start = &start;
            let appender = &appender;
            producers.push(scope.spawn(move || {
                let first = format!("t{tid}-0");
                append_message(appender, &first).unwrap();
                let mut accepted = vec![first];
                start.wait();
                for i in 1..200 {
                    let message = format!("t{tid}-{i}");
                    if append_message(appender, &message).is_ok() {
                        accepted.push(message);
                    }
                }
                accepted
            }));
        }
        start.wait();
        drop(guard);
        let mut accepted = Vec::new();
        for producer in producers {
            accepted.extend(producer.join().unwrap());
        }
        accepted
    });

    let mut delivered = sink.messages();
    delivered.sort_unstable();
    accepted.sort_unstable();
    assert_eq!(delivered, accepted);
    assert!(append_message(&appender, "after shutdown").is_err());
}

fn append_message(appender: &Async, message: &str) -> Result<(), Error> {
    appender.append(
        &RecordBuilder::now().message(Message::str(message)).build(),
        &(),
    )
}

struct ReleaseOnDrop<'a>(&'a Barrier);

impl Drop for ReleaseOnDrop<'_> {
    fn drop(&mut self) {
        self.0.wait();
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

    // Record 1 enters `GatedAppender::append`, freeing the single bounded queue slot.
    append_message(&async_append, "first").unwrap();
    entered_append_rx.recv().unwrap();
    let release = ReleaseOnDrop(&append_gate);

    // Record 2 fills the 1-slot queue; record 3 overflows and is dropped without error.
    append_message(&async_append, "second").unwrap();
    append_message(&async_append, "dropped").unwrap();

    let started = Barrier::new(2);
    let seen_after_flush = thread::scope(|scope| {
        let flush_thread = scope.spawn(|| {
            started.wait();
            guard.flush().unwrap();
            seen.lock().unwrap().clone()
        });
        started.wait();
        drop(release);
        flush_thread.join().unwrap()
    });

    assert_eq!(seen_after_flush, vec!["first", "second"]);
}

#[test]
fn async_appender_drains_blocked_producer_on_shutdown_without_deadlock() {
    let (entered_append_tx, entered_append_rx) = mpsc::channel();
    let append_gate = Arc::new(Barrier::new(2));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (appender, guard) = AsyncBuilder::new("it-async-blocked-shutdown")
        .max_buffered_records(NonZeroUsize::new(1).unwrap())
        .overflow_block()
        .append(GatedAppender {
            entered_append_tx,
            append_gate: append_gate.clone(),
            block_first_append: AtomicBool::new(true),
            seen: seen.clone(),
        })
        .build()
        .unwrap();

    append_message(&appender, "first").unwrap();
    entered_append_rx.recv().unwrap();
    let release = ReleaseOnDrop(&append_gate);
    append_message(&appender, "second").unwrap();

    let started = Barrier::new(2);
    let third = thread::scope(|scope| {
        let producer = scope.spawn(|| {
            started.wait();
            append_message(&appender, "third")
        });
        started.wait();
        drop(release);
        drop(guard);
        producer.join().unwrap()
    });

    let mut expected = vec!["first", "second"];
    match third {
        Ok(()) => expected.push("third"),
        Err(err) => assert_eq!(err.message(), "async appender has shut down"),
    }
    assert_eq!(*seen.lock().unwrap(), expected);
}

#[derive(Debug)]
struct PanickingAppender {
    append_step: AtomicUsize,
}

impl Append for PanickingAppender {
    fn append(&self, _: &Record, _: &dyn Context) -> Result<(), Error> {
        match self.append_step.fetch_add(1, Ordering::Relaxed) {
            0 => panic!("static panic"),
            1 => panic!("{}", String::from("owned panic")),
            2 => panic_any(404u32),
            _ => Ok(()),
        }
    }
}

#[test]
fn async_appender_isolates_worker_errors_and_panics_and_surfaces_callsite_context_errors() {
    let worker_errors = RecordingErrorSink::default();
    let healthy_sink = RecordingAppender::default();

    let (async_append, guard) = AsyncBuilder::new("it-async-isolation")
        .error_sink(worker_errors.clone())
        .append(PanickingAppender {
            append_step: AtomicUsize::new(0),
        })
        .append(FailingAppender::new("disk full"))
        .append(healthy_sink.clone())
        .build()
        .unwrap();

    // Callsite context errors happen synchronously before enqueueing.
    assert!(
        async_append
            .append(
                &RecordBuilder::now()
                    .message(Message::static_str("skip"))
                    .build(),
                &FailingContext::new("callsite context failure"),
            )
            .is_err()
    );

    let logger = LoggerBuilder::new().append(async_append).build();

    logforth::info!(logger, "m1");
    logforth::info!(logger, "m2");
    logforth::info!(logger, "m3");
    logforth::info!(logger, "m4");
    guard.flush().unwrap();

    // All four records still reached the healthy sibling appender.
    assert_eq!(healthy_sink.messages(), vec!["m1", "m2", "m3", "m4"]);

    // The worker reports three appender panics and four disk errors.
    assert_eq!(worker_errors.errors().len(), 7);
}

#[test]
fn async_appender_validates_thread_name_and_requires_inner_appender() {
    assert!(
        AsyncBuilder::new("bad\0worker")
            .append(RecordingAppender::default())
            .build()
            .is_err()
    );

    assert!(
        AsyncBuilder::new("empty-async")
            .overflow_block()
            .build()
            .is_err()
    );
}
