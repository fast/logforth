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

use std::cell::Cell;
use std::collections::BTreeMap;
use std::fmt;
use std::io::Write as _;
use std::pin::Pin;
use std::pin::pin;
use std::sync::mpsc;
use std::task::Context;
use std::task::Poll;
use std::task::Waker;
use std::time::Duration;

use fastrace::Span;
use fastrace::collector::SpanContext;
use fastrace::collector::SpanId;
use fastrace::collector::TraceId;
use logforth::Logger;
use logforth::append::asynchronous::AsyncBuilder;
use logforth::append::fastrace::FastraceEvent;
use logforth::append::file::File;
use logforth::append::file::FileBuilder;
use logforth::bridge::log::LogBridge;
use logforth::diagnostic::Diagnostic;
use logforth::diagnostic::StaticDiagnostic;
use logforth::diagnostic::ThreadLocalDiagnostic;
use logforth::diagnostic::fastrace::FastraceDiagnostic;
use logforth::diagnostic::task_local::FutureExt;
use logforth::diagnostic::task_local::TaskLocalDiagnostic;
use logforth::error::BlackHoleErrorSink;
use logforth::error::Error;
use logforth::error::StderrErrorSink;
use logforth::filter::LevelFilter;
use logforth::filter::rustlog::RustLogFilter;
use logforth::filter::rustlog::RustLogFilterBuilder;
use logforth::kv;
use logforth::layout::Layout;
use logforth::layout::google_cloud_logging::GoogleCloudLoggingLayout;
use logforth::layout::json;
use logforth::layout::json::JsonLayout;
use logforth::layout::logfmt;
use logforth::layout::logfmt::LogfmtLayout;
use logforth::layout::text;
use logforth::layout::text::TextLayout;
use logforth::record::Level;
use logforth::record::Record;
use tests_integration::RecordingAppender;

#[test]
fn native_macros_async_promotion_and_layout_module_reexports() {
    let sink = RecordingAppender::default();
    let (async_append, guard) = AsyncBuilder::new("logforth")
        .error_sink(StderrErrorSink::new())
        .append(sink.clone())
        .build()
        .unwrap();
    let logger = logforth::builder()
        .error_sink(BlackHoleErrorSink::new())
        .dispatch(|d| {
            d.diagnostic(ThreadLocalDiagnostic::new())
                .diagnostic(TaskLocalDiagnostic::new())
                .append(async_append)
        })
        .build();
    {
        let _scope = ThreadLocalDiagnostic::scope([("tenant", "acme")]);
        let task = async {
            let count = 3_u64;
            let batch = BTreeMap::from([("count", count)]);
            let batch_field = kv::serde(&batch);
            std::future::ready(()).await;
            logforth::trace!(logger, "trace");
            logforth::debug!(logger, "debug");
            logforth::info!(
                logger,
                ["batch" = batch_field, "ready" = true],
                "batch {count}"
            );
            logforth::warn!(logger, "warn");
            logforth::error!(logger, "error");
            logforth::fatal!(logger, "fatal");
        }
        .with_task_local_context([("task", "query")]);
        let task: Pin<&mut (dyn Future<Output = ()> + Send)> = pin!(task);
        assert_eq!(
            task.poll(&mut Context::from_waker(Waker::noop())),
            Poll::Ready(())
        );
    }
    logforth::log!(logger, Level::Info2, "outside");
    guard.flush().unwrap();

    let events = sink.events();
    let expected = [
        (Level::Trace, "trace"),
        (Level::Debug, "debug"),
        (Level::Info, "batch 3"),
        (Level::Warn, "warn"),
        (Level::Error, "error"),
        (Level::Fatal, "fatal"),
        (Level::Info2, "outside"),
    ];
    assert_eq!(events.len(), expected.len());
    for (event, (level, payload)) in events.iter().zip(expected) {
        event.record.with(|r| {
            assert_eq!(r.level(), level);
            assert_eq!(r.payload().to_string(), payload);
        });
    }
    let diagnostics = [
        ("tenant".to_owned(), "acme".to_owned()),
        ("task".to_owned(), "query".to_owned()),
    ];
    for event in &events[..6] {
        assert_eq!(event.diagnostics, diagnostics);
    }
    assert!(events[6].diagnostics.is_empty());
    events[2].record.with(|record| {
        let fields = record.key_values();
        assert_eq!(fields.get("ready").unwrap().to_bool(), Some(true));
        let batch = fields.get("batch").unwrap().to_map().unwrap();
        assert_eq!(batch.get("count").unwrap().to_u64(), Some(3));

        let layouts: [&dyn Layout; 3] = [
            &JsonLayout::new().timezone(json::jiff::tz::TimeZone::UTC),
            &LogfmtLayout::new().timezone(logfmt::jiff::tz::TimeZone::UTC),
            &TextLayout::new().timezone(text::jiff::tz::TimeZone::UTC),
        ];
        for layout in layouts {
            let mut buf = Vec::new();
            layout.format(&record, &(), &mut buf).unwrap();
            assert!(std::str::from_utf8(&buf).unwrap().contains("batch 3"));
        }
    });
}

#[test]
fn reentrant_logging_inside_display_fmt_completes_without_deadlock() {
    struct Reentrant<'a> {
        logger: &'a Logger,
        bridge: &'a LogBridge,
        emitted: Cell<bool>,
    }

    impl fmt::Display for Reentrant<'_> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            // Both the layout and the owned snapshot can format this argument.
            if !self.emitted.replace(true) {
                logforth::debug!(self.logger, "inner native");
                <LogBridge as log::Log>::log(
                    self.bridge,
                    &log::Record::builder()
                        .level(log::Level::Debug)
                        .args(format_args!("inner bridged"))
                        .build(),
                );
            }
            f.write_str("outer")
        }
    }

    #[derive(Debug)]
    struct PayloadLayout;

    impl Layout for PayloadLayout {
        fn format(
            &self,
            record: &Record,
            _: &dyn Diagnostic,
            buf: &mut Vec<u8>,
        ) -> Result<(), Error> {
            write!(buf, "{}", record.payload()).unwrap();
            Ok(())
        }
    }

    let first = RecordingAppender::with_layout(PayloadLayout);
    let second = RecordingAppender::with_layout(PayloadLayout);
    let logger = logforth::builder()
        .dispatch(|d| d.append(first.clone()))
        .dispatch(|d| d.append(second.clone()))
        .build();
    let (done, completed) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let bridge = LogBridge::new(logger.clone());
        let outer = Reentrant {
            logger: &logger,
            bridge: &bridge,
            emitted: Cell::new(false),
        };
        logforth::info!(logger, "{outer}");
        done.send(()).unwrap();
    });
    completed
        .recv_timeout(Duration::from_secs(10))
        .expect("reentrant logging must complete");
    worker.join().unwrap();
    for sink in [first, second] {
        assert_eq!(sink.lines(), ["inner native", "inner bridged", "outer"]);
    }
}

#[test]
fn multi_dispatch_pipeline_isolates_filters_diagnostics_and_sinks() {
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
    let fatals = RecordingAppender::with_layout(GoogleCloudLoggingLayout::new());
    let logger = logforth::builder()
        .dispatch(|d| {
            d.filter(filter)
                .diagnostic(FastraceDiagnostic::new())
                .diagnostic(StaticDiagnostic::new([
                    ("service", "payments"),
                    ("region", "us-east"),
                ]))
                .append(audit)
                .append(FastraceEvent::new())
        })
        .dispatch(|d| {
            d.filter(LevelFilter::MoreSevereEqual(Level::Warn))
                .diagnostic(ThreadLocalDiagnostic::new())
                .append(warnings.clone())
        })
        .dispatch(|d| {
            d.filter(LevelFilter::MoreSevereEqual(Level::Fatal))
                .append(fatals.clone())
        })
        .build();
    {
        let root = Span::root("settle", SpanContext::new(TraceId(0x42), SpanId(0)));
        let _span = root.set_local_parent();
        let _scope = ThreadLocalDiagnostic::scope([("req_id", "req-9")]);
        let bridge = LogBridge::new(logger.clone());
        for (level, target, message) in [
            (log::Level::Debug, "app::billing", "invoice debug"),
            (log::Level::Info, "app::noise", "ignored info"),
        ] {
            <LogBridge as log::Log>::log(
                &bridge,
                &log::Record::builder()
                    .level(level)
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
    for (line, message, kvs) in [
        (
            lines[0],
            "invoice debug",
            r#"{"logforth.log_target":"app::billing"}"#,
        ),
        (
            lines[1],
            "settlement delayed",
            r#"{"region":"eu-central","amount":99}"#,
        ),
    ] {
        let (record, diags) = line.split_once(r#","context":{"#).unwrap();
        assert!(record.ends_with(&format!(r#""message":"{message}","attributes":{kvs}"#)));
        assert!(diags.contains(r#""service":"payments""#));
        assert!(diags.contains(r#""region":"us-east""#));
        assert!(diags.contains(r#""trace_id":"00000000000000000000000000000042""#));
        assert!(!line.contains(r#""req_id""#));
    }
}
