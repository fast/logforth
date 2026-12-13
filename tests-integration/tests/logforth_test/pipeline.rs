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

use std::collections::BTreeMap;
use std::pin::Pin;
use std::pin::pin;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::task::Context;
use std::task::Poll;
use std::task::Waker;
use std::time::Duration;
use std::time::SystemTime;

use fastrace::Span;
use fastrace::collector::SpanContext;
use fastrace::collector::SpanId;
use fastrace::collector::TraceId;
use logforth::append::Append;
use logforth::append::Filtered;
use logforth::append::WithContext;
use logforth::append::asynchronous::AsyncBuilder;
use logforth::append::file::File;
use logforth::append::file::FileBuilder;
use logforth::bridge::log::LogBridge;
use logforth::clock::Clock;
use logforth::context;
use logforth::context::ThreadLocalContext;
use logforth::context::fastrace::FastraceContext;
use logforth::context::task_local::FutureExt;
use logforth::context::task_local::TaskLocalContext;
use logforth::error::BlackHoleErrorSink;
use logforth::error::Error;
use logforth::error::StderrErrorSink;
use logforth::filter::LevelFilter;
use logforth::filter::rustlog::RustLogFilter;
use logforth::filter::rustlog::RustLogFilterBuilder;
use logforth::kv;
use logforth::layout::json::JsonLayout;
use logforth::layout::logfmt::LogfmtLayout;
use logforth::record::Level;
use logforth::record::Record;
use tests_integration::RecordingAppender;

#[test]
fn async_json_preserves_the_log_bridge_call_time() {
    #[derive(Debug)]
    struct ManualClock(AtomicU64);

    impl Clock for ManualClock {
        fn now(&self) -> SystemTime {
            SystemTime::UNIX_EPOCH + Duration::from_millis(self.0.load(Ordering::Relaxed))
        }
    }

    #[derive(Debug)]
    struct GatedSink(Mutex<RecordingAppender>);

    impl Append for GatedSink {
        fn append(&self, record: &Record, ctx: &dyn context::Context) -> Result<(), Error> {
            self.0.lock().unwrap().append(record, ctx)
        }
    }

    let clock = Arc::new(ManualClock(AtomicU64::new(1_234)));
    let output = RecordingAppender::with_layout(JsonLayout::new().utc());
    let sink = Arc::new(GatedSink(Mutex::new(output)));
    let (async_append, guard) = AsyncBuilder::new("bridge-clock")
        .append(sink.clone())
        .build()
        .unwrap();
    let logger = logforth::builder()
        .clock(clock.clone())
        .append(async_append)
        .build();
    let bridge = LogBridge::new(logger);

    // Keep the worker from formatting the record until the clock has advanced.
    let gate = sink.0.lock().unwrap();
    <LogBridge as log::Log>::log(
        &bridge,
        &log::Record::builder()
            .level(log::Level::Info)
            .args(format_args!("bridged"))
            .build(),
    );
    clock.0.fetch_add(1_000, Ordering::Relaxed);
    drop(gate);
    guard.flush().unwrap();

    let lines = sink.0.lock().unwrap().lines();
    assert_eq!(lines.len(), 1);
    let record: serde_json::Value = serde_json::from_str(&lines[0]).unwrap();
    assert_eq!(record["timestamp"], "1970-01-01T00:00:01.234000Z");
}

#[test]
fn async_promotion_preserves_thread_and_task_local_context_and_serde_kv() {
    let sink = RecordingAppender::default();
    let (async_append, guard) = AsyncBuilder::new("logforth")
        .error_sink(StderrErrorSink::new())
        .append(sink.clone())
        .build()
        .unwrap();
    let logger = logforth::builder()
        .error_sink(BlackHoleErrorSink::new())
        .context(ThreadLocalContext::new())
        .context(TaskLocalContext::new())
        .append(async_append)
        .build();
    {
        let _scope = ThreadLocalContext::scope([("tenant", "acme")]);
        let task = async {
            let count = 3_u64;
            let batch = BTreeMap::from([("count", count)]);
            let batch_field = kv::serde(&batch);
            std::future::ready(()).await;
            logforth::info!(
                logger,
                ["batch" = batch_field, "ready" = true],
                "batch {count}"
            );
        }
        .with_task_local_context([("task", "query")]);
        let task: Pin<&mut (dyn Future<Output = ()> + Send)> = pin!(task);
        assert_eq!(
            task.poll(&mut Context::from_waker(Waker::noop())),
            Poll::Ready(())
        );
    }
    guard.flush().unwrap();

    let events = sink.events();
    assert_eq!(events.len(), 1);
    let context = [
        ("tenant".to_owned(), "acme".to_owned()),
        ("task".to_owned(), "query".to_owned()),
    ];
    assert_eq!(events[0].context, context);
    events[0].record.with(|record| {
        assert_eq!(record.message().unwrap().to_string(), "batch 3");
        let fields = record.key_values();
        assert_eq!(fields.get("ready").unwrap().to_bool(), Some(true));
        let batch = fields.get("batch").unwrap().to_map().unwrap();
        assert_eq!(batch.get("count").unwrap().to_u64(), Some(3));
    });
}

#[test]
fn multi_appender_pipeline_isolates_filters_context_and_sinks() {
    let dir = tempfile::tempdir().unwrap();
    let filter: RustLogFilter = RustLogFilterBuilder::from_spec("warn,app::billing=debug")
        .unwrap()
        .build();
    let file: File = FileBuilder::new(dir.path(), "audit")
        .filename_suffix("jsonl")
        .layout(JsonLayout::new().utc())
        .build()
        .unwrap();
    let (audit, guard) = AsyncBuilder::new("logforth-audit")
        .append(file)
        .build()
        .unwrap();
    let warnings = RecordingAppender::with_layout(LogfmtLayout::new().utc());
    let fatals = RecordingAppender::default();
    let logger = logforth::builder()
        .append(
            WithContext::new(Filtered::new(audit).filter(filter))
                .context(FastraceContext::new())
                .fields([("service", "payments"), ("region", "us-east")]),
        )
        .append(
            WithContext::new(
                Filtered::new(warnings.clone()).filter(LevelFilter::MoreSevereEqual(Level::Warn)),
            )
            .context(ThreadLocalContext::new()),
        )
        .append(Filtered::new(fatals.clone()).filter(LevelFilter::MoreSevereEqual(Level::Fatal)))
        .build();
    {
        let root = Span::root("settle", SpanContext::new(TraceId(0x42), SpanId(0)));
        let _span = root.set_local_parent();
        let _scope = ThreadLocalContext::scope([("req_id", "req-9")]);
        let bridge = LogBridge::new(logger.clone());
        for (level, target, message) in [
            (log::Level::Debug, "app::billing", "invoice debug"),
            (log::Level::Info, "app::noise", "ignored info"),
        ] {
            <LogBridge as log::Log>::log(
                &bridge,
                &log::Record::builder()
                    .level(level)
                    .module_path_static(Some("app::transport"))
                    .target(target)
                    .args(format_args!("{message}"))
                    .build(),
            );
        }
        logforth::warn!(
            logger,
            ["region" = "eu-central", "amount" = 99_i64],
            "settlement delayed"
        );
    }
    guard.flush().unwrap();

    assert!(fatals.events().is_empty());
    let lines = warnings.lines();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].contains(r#"message="settlement delayed""#));
    for field in ["req_id=req-9", "region=eu-central", "amount=99"] {
        assert!(lines[0].split_whitespace().any(|word| word == field));
    }
    assert!(!lines[0].contains("service=payments"));

    let audit = std::fs::read_to_string(dir.path().join("audit.jsonl")).unwrap();
    let lines: Vec<_> = audit.lines().collect();
    assert_eq!(lines.len(), 2);
    for (line, level, module, message, attributes) in [
        (lines[0], "DEBUG", "app::billing", "invoice debug", None),
        (
            lines[1],
            "WARN",
            module_path!(),
            "settlement delayed",
            Some(serde_json::json!({"region": "eu-central", "amount": 99})),
        ),
    ] {
        let record = serde_json::from_str::<serde_json::Value>(line).unwrap();
        assert_eq!(record["module_path"], module);
        assert_eq!(record["message"], message);
        assert_eq!(record["level"], level);
        assert_eq!(record.get("attributes"), attributes.as_ref());
        let context = &record["context"];
        assert_eq!(context["service"], "payments");
        assert_eq!(context["region"], "us-east");
        assert_eq!(context["trace_id"], "00000000000000000000000000000042");
        assert!(context.get("req_id").is_none());
    }
}
