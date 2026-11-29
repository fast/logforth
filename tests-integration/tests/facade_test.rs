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
use std::pin::pin;
use std::process::Command;
use std::sync::mpsc;
use std::task::Context;
use std::task::Poll;
use std::task::Waker;
use std::time::Duration;

use logforth::Diagnostic;
use logforth::Error;
use logforth::Layout;
use logforth::Logger;
use logforth::append::asynchronous::AsyncBuilder;
use logforth::bridge::log::LogBridge;
use logforth::diagnostic::TaskLocalDiagnostic;
use logforth::diagnostic::ThreadLocalDiagnostic;
use logforth::diagnostic::task_local::FutureExt;
use logforth::kv::ValueOwned;
use logforth::layout::JsonLayout;
use logforth::layout::LogfmtLayout;
use logforth::layout::TextLayout;
use logforth::record::Level;
use logforth::record::LevelFilter;
use logforth::record::Record;
use logforth::starter_log;
use logforth::starter_log::LogStarterExt;
use tests_integration::RecordingAppender;
use tests_integration::RecordingErrorSink;

#[test]
fn facade_native_macros_async_promotion_and_layout_module_reexports() {
    let sink = RecordingAppender::default();
    let appender = AsyncBuilder::new("facade")
        .append(sink.clone())
        .build()
        .unwrap();
    let logger = logforth::builder()
        .dispatch(|d| {
            d.diagnostic(ThreadLocalDiagnostic::new())
                .diagnostic(TaskLocalDiagnostic::new())
                .append(appender)
        })
        .build();
    {
        let _scope = ThreadLocalDiagnostic::scope([("tenant", "acme")]);
        let task = async {
            let count = 3_u64;
            let batch = ValueOwned::from_serde(&BTreeMap::from([("count", count)]));
            logforth::trace!(logger, "trace");
            logforth::debug!(logger, "debug");
            logforth::info!(logger, ["batch" = batch, "ready" = true], "batch {count}");
            logforth::warn!(logger, "warn");
            logforth::error!(logger, "error");
            logforth::fatal!(logger, "fatal");
        }
        .with_task_local_context([("task", "query")]);
        assert_eq!(
            pin!(task).poll(&mut Context::from_waker(Waker::noop())),
            Poll::Ready(())
        );
    }
    logforth::log!(logger, Level::Info2, "outside");
    logger.flush();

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
            &JsonLayout::new().timezone(logforth::layout::json::jiff::tz::TimeZone::UTC),
            &LogfmtLayout::new().timezone(logforth::layout::logfmt::jiff::tz::TimeZone::UTC),
            &TextLayout::new()
                .no_color()
                .timezone(logforth::layout::text::jiff::tz::TimeZone::UTC),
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
fn starter_log_custom_layout_filter_and_error_sink_wiring() {
    #[derive(Debug)]
    struct FailingLayout;

    impl Layout for FailingLayout {
        fn format(&self, _: &Record, _: &dyn Diagnostic, _: &mut Vec<u8>) -> Result<(), Error> {
            Err(Error::new("layout failed"))
        }
    }

    let _ = format!("{:?}", starter_log::testing());
    for preset in [
        starter_log::stdout(),
        starter_log::stderr(),
        starter_log::testing(),
    ] {
        let error_sink = RecordingErrorSink::default();
        let logger = preset
            .filter(LevelFilter::MoreSevereEqual(Level::Warn))
            .layout(FailingLayout)
            .error_sink(error_sink.clone())
            .try_build()
            .unwrap();
        logforth::info!(logger, "filtered");
        assert!(error_sink.errors().is_empty());
        logforth::error!(logger, "layout fails");
        assert_eq!(error_sink.errors().len(), 1);
    }
}

fn in_child(test: &str, rust_log: &str, check: impl FnOnce()) {
    const CHILD: &str = "LOGFORTH_FACADE_CHILD";
    if std::env::var(CHILD).as_deref() == Ok(test) {
        check();
    } else {
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test])
            .env(CHILD, test)
            .env("RUST_LOG", rust_log)
            .status()
            .unwrap();
        assert!(status.success(), "{test} exited with {status}");
    }
}

#[test]
fn child_starter_log_valid_rust_log_sets_max_level_and_rejects_second_install() {
    in_child(
        "child_starter_log_valid_rust_log_sets_max_level_and_rejects_second_install",
        "info,my_app::query=warn",
        || {
            starter_log::testing().install();
            assert_eq!(log::max_level(), log::LevelFilter::Info);
            assert!(log::log_enabled!(target: "my_app::query", log::Level::Info));
            assert!(!log::log_enabled!(target: "my_app::http", log::Level::Debug));
            assert!(logforth::builder().try_install().is_err());
            assert!(Logger::noop().try_install().is_err());
            assert!(starter_log::stderr().try_install().is_err());
        },
    );
}

#[test]
fn child_starter_log_invalid_rust_log_fails_fast_unless_filter_overridden() {
    in_child(
        "child_starter_log_invalid_rust_log_fails_fast_unless_filter_overridden",
        "info,crate1=invalid",
        || {
            assert!(starter_log::testing().try_install().is_err());
            assert!(starter_log::stdout().try_build().is_err());
            assert_eq!(log::max_level(), log::LevelFilter::Off);
            assert!(
                starter_log::testing()
                    .filter(LevelFilter::MoreSevereEqual(Level::Warn))
                    .try_install()
                    .is_ok()
            );
            assert_eq!(log::max_level(), log::LevelFilter::Warn);
        },
    );
}
