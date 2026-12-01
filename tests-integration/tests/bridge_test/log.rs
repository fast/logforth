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
use std::error::Error as _;
use std::fmt;
use std::process::Command;

use log::Log as _;
use log::kv::Source;
use log::kv::Value;
use log::kv::VisitSource;
use logforth::bridge::log::LogBridge;
use logforth::filter::rustlog::RustLogFilterBuilder;
use logforth::kv::ValueOwned;
use logforth::kv::ValueView;
use logforth::record::Level;
use logforth::record::LevelFilter;
use logforth::record::RecordBuilder;
use serde::Serialize;
use tests_integration::RecordingAppender;

fn recording_bridge(filter: impl logforth::Filter) -> (LogBridge, RecordingAppender) {
    let appender = RecordingAppender::default();
    let logger = logforth::builder()
        .dispatch(|d| d.filter(filter).append(appender.clone()))
        .build();
    (LogBridge::from(logger), appender)
}

#[test]
fn max_level_accessors_enabled_and_flush() {
    struct CountingSource(Cell<usize>);

    impl Source for CountingSource {
        fn visit<'a>(&'a self, _: &mut dyn VisitSource<'a>) -> Result<(), log::kv::Error> {
            self.0.set(self.0.get() + 1);
            Ok(())
        }
    }

    let noop = LogBridge::default();
    assert_eq!(noop.max_level(), log::LevelFilter::Off);
    assert!(!noop.logger().enabled(Level::Error));
    for (filter, expected) in [
        (LevelFilter::Equal(Level::Fatal), log::LevelFilter::Off),
        (LevelFilter::Equal(Level::Error2), log::LevelFilter::Off),
        (LevelFilter::Equal(Level::Error), log::LevelFilter::Error),
        (LevelFilter::Equal(Level::Info), log::LevelFilter::Info),
        (LevelFilter::All, log::LevelFilter::Trace),
    ] {
        assert_eq!(recording_bridge(filter).0.max_level(), expected);
    }

    let appender = RecordingAppender::default();
    let logger = logforth::builder()
        .dispatch(|d| {
            d.filter(LevelFilter::Equal(Level::Debug))
                .append(appender.clone())
        })
        .dispatch(|d| {
            d.filter(LevelFilter::Equal(Level::Info))
                .append(appender.clone())
        })
        .build();
    let bridge = LogBridge::from(logger);
    assert_eq!(bridge.max_level(), log::LevelFilter::Debug);
    let source = CountingSource(Cell::new(0));
    for (level, enabled) in [
        (log::Level::Warn, false),
        (log::Level::Trace, false),
        (log::Level::Debug, true),
    ] {
        let record = log::Record::builder()
            .level(level)
            .args(format_args!("bridge"))
            .key_values(&source)
            .build();
        assert_eq!(bridge.enabled(record.metadata()), enabled);
        bridge.log(&record);
    }
    assert_eq!(source.0.get(), 1);
    assert_eq!(appender.payloads(), ["bridge"]);

    bridge.flush();
    assert_eq!(appender.flush_count(), 2);
    bridge.logger().log(
        &RecordBuilder::new()
            .level(Level::Info)
            .payload(format_args!("borrowed"))
            .build(),
    );
    bridge.into_logger().log(
        &RecordBuilder::new()
            .level(Level::Debug)
            .payload(format_args!("recovered"))
            .build(),
    );
    assert_eq!(appender.payloads(), ["bridge", "borrowed", "recovered"]);
}

#[test]
fn record_metadata_and_explicit_target_precedence() {
    let filter = RustLogFilterBuilder::from_spec("info,my_app::query=warn")
        .unwrap()
        .build();
    let (bridge, appender) = recording_bridge(filter);
    bridge.log(
        &log::Record::builder()
            .level(log::Level::Info)
            .module_path_static(Some("app"))
            .file_static(Some("src/main.rs"))
            .line(Some(42))
            .target("app")
            .build(),
    );
    appender.events()[0].record.with(|r| {
        assert_eq!(r.logger_name(), None);
        assert_eq!(r.module_path_static(), Some("app"));
        assert_eq!(r.file_static(), Some("src/main.rs"));
        assert_eq!(r.line(), Some(42));
        assert!(r.key_values().is_empty());
    });

    let module = String::from("my_app::query");
    let file = String::from("src/query.rs");
    let fields = [("target", "my_app::query")];
    for (module, target, extra) in [
        (Some(module.as_str()), "app", false),
        (Some(module.as_str()), "app", true),
        (Some(module.as_str()), "", false),
        (None, "app", false),
    ] {
        let mut record = log::Record::builder();
        record
            .level(log::Level::Info)
            .module_path(module)
            .file(Some(&file))
            .line(Some(8))
            .target(target);
        if extra {
            record.key_values(&fields);
        }
        let before = appender.events().len();
        bridge.log(&record.build());
        let events = appender.events();
        assert_eq!(events.len(), before + 1);
        events[before].record.with(|r| {
            assert_eq!(r.module_path(), module);
            assert_eq!(r.module_path_static(), None);
            assert_eq!(r.file(), Some(file.as_str()));
            assert_eq!(r.file_static(), None);
            assert_eq!(r.line(), Some(8));
            let mut pairs = r.key_values().iter().map(|(k, v)| (k.as_str(), v.to_str()));
            assert_eq!(r.logger_name(), Some(target));
            if extra {
                assert_eq!(pairs.next(), Some(("target", Some("my_app::query"))));
            }
            assert_eq!(pairs.next(), None);
        });
    }

    let mut quiet = log::Record::builder();
    quiet
        .level(log::Level::Info)
        .module_path_static(Some("app"))
        .target("my_app::query")
        .args(format_args!("quiet target"))
        .key_values(&[("target", "app")]);
    let before = appender.events().len();
    assert!(bridge.enabled(quiet.build().metadata()));
    bridge.log(&quiet.build());
    assert_eq!(appender.events().len(), before);
    bridge.log(&quiet.level(log::Level::Warn).build());
    let events = appender.events();
    assert_eq!(events.len(), before + 1);
    events[before]
        .record
        .with(|r| assert_eq!(r.level(), Level::Warn));
}

#[test]
fn named_bridge_supplies_a_default_name_and_respects_target_overrides() {
    let (root, appender) = recording_bridge(LevelFilter::All);
    let bridge = LogBridge::new(root.logger().named("service"));
    for target in ["app", "audit"] {
        bridge.log(
            &log::Record::builder()
                .module_path_static(Some("app"))
                .target(target)
                .build(),
        );
    }
    let events = appender.events();
    events[0]
        .record
        .with(|r| assert_eq!(r.logger_name(), Some("service")));
    events[1]
        .record
        .with(|r| assert_eq!(r.logger_name(), Some("audit")));
}

#[test]
fn structured_kv_primitives_borrowed_strings_and_serde_trees() {
    #[derive(Serialize)]
    enum State {
        Ready(u32),
    }

    #[derive(Serialize)]
    struct Tree {
        groups: BTreeMap<&'static str, Vec<State>>,
        bytes: ValueOwned,
    }

    let (bridge, appender) = recording_bridge(LevelFilter::All);
    let dynamic_key = String::from("dynamic");
    let text = String::from("string value");
    let tree = Tree {
        groups: BTreeMap::from([("jobs", vec![State::Ready(7)])]),
        bytes: ValueOwned::bytes([0, 255]),
    };
    let previous_max = log::max_level();
    log::set_max_level(bridge.max_level());
    log::info!(logger: bridge,
        null = None::<bool>, flag = true, unsigned = u64::MAX, signed = -9_i64,
        wide_unsigned = u128::MAX, wide_signed = i128::MIN, float = 1.25, character = '界',
        borrowed = &text[..6], (dynamic_key.as_str()) = text,
        debug:? = ["x"], display:% = format_args!("job {}", 7),
        error:err = std::io::Error::other("offline"), tree:serde = tree;
        "structured"
    );
    log::set_max_level(previous_max);

    appender.events()[0].record.with(|r| {
        let fields = r.key_values();
        let field = |name: &str| fields.get(name).unwrap();
        assert!(field("null").is_none());
        assert_eq!(field("flag").to_bool(), Some(true));
        assert!(matches!(field("unsigned"), ValueView::U64(u64::MAX)));
        assert!(matches!(field("signed"), ValueView::I64(-9)));
        assert_eq!(field("wide_unsigned").to_u128(), Some(u128::MAX));
        assert_eq!(field("wide_signed").to_i128(), Some(i128::MIN));
        assert_eq!(field("float").to_f64(), Some(1.25));
        assert_eq!(field("character").to_char(), Some('界'));
        assert_eq!(field("borrowed").to_str(), Some("string"));
        assert_eq!(field("dynamic").to_str(), Some("string value"));
        let key = |name: &str| {
            fields
                .iter()
                .map(|(k, _)| k)
                .find(|k| k.as_str() == name)
                .unwrap()
        };
        assert_eq!(key("borrowed").to_static_str(), Some("borrowed"));
        assert_eq!(key("dynamic").to_static_str(), None);
        assert_eq!(field("debug").to_str(), Some(r#"["x"]"#));
        assert_eq!(field("display").to_str(), Some("job 7"));
        assert_eq!(field("error").to_str(), Some("offline"));
        let tree = field("tree").to_map().unwrap();
        assert_eq!(tree.get("bytes").unwrap().to_bytes(), Some(&[0, 255][..]));
        let groups = tree.get("groups").unwrap().to_map().unwrap();
        let jobs = groups.get("jobs").unwrap().to_list().unwrap();
        assert_eq!(jobs.len(), 1);
        let state = jobs.iter().next().unwrap().to_map().unwrap();
        assert_eq!(state.get("Ready").unwrap().to_i64(), Some(7));
    });
}

#[test]
fn fallible_kv_source_and_failing_display_never_panic() {
    struct PartialSource;

    impl Source for PartialSource {
        fn visit<'a>(&'a self, visitor: &mut dyn VisitSource<'a>) -> Result<(), log::kv::Error> {
            visitor.visit_pair("first".into(), Value::from(7_u64))?;
            Err(log::kv::Error::msg("boom"))
        }
    }

    struct FailingDisplay;

    impl fmt::Display for FailingDisplay {
        fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
            Err(fmt::Error)
        }
    }

    impl Serialize for FailingDisplay {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.collect_str(self)
        }
    }

    let (bridge, appender) = recording_bridge(LevelFilter::All);
    bridge.log(
        &log::Record::builder()
            .target("audit")
            .key_values(&PartialSource)
            .build(),
    );
    appender.events()[0].record.with(|r| {
        let fields = r.key_values();
        assert_eq!(r.logger_name(), Some("audit"));
        assert_eq!(fields.get("first").unwrap().to_u64(), Some(7));
    });

    assert!(ValueOwned::try_from_serde(&FailingDisplay).is_err());
    let fallback = ValueOwned::from_serde(&FailingDisplay);
    bridge.log(
        &log::Record::builder()
            .key_values(&[("failure", Value::from_display(&FailingDisplay))])
            .build(),
    );
    appender.events()[1].record.with(|r| {
        for value in [fallback.view(), r.key_values().get("failure").unwrap()] {
            let message = value.to_str().unwrap();
            assert!(
                message.starts_with("<serde error: ") && message.ends_with('>'),
                "{message}"
            );
        }
    });
}

#[test]
fn child_global_try_install_sets_max_level_and_preserves_it_on_duplicate_install() {
    const CHILD: &str = "LOGFORTH_TEST_BRIDGE_INSTALL_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "log::child_global_try_install_sets_max_level_and_preserves_it_on_duplicate_install",
            ])
            .env(CHILD, "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }

    let (bridge, appender) = recording_bridge(LevelFilter::MoreSevereEqual(Level::Info));
    bridge.try_install().unwrap();
    assert_eq!(log::max_level(), log::LevelFilter::Info);
    log::info!("visible");
    log::debug!("hidden");
    assert_eq!(appender.payloads(), ["visible"]);
    let err = LogBridge::default().try_install().unwrap_err();
    assert!(err.source().unwrap().is::<log::SetLoggerError>());
    assert_eq!(log::max_level(), log::LevelFilter::Info);
}
