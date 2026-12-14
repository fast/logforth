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
use std::process::Command;
use std::time::SystemTime;

use log::Log as _;
use log::kv::Key;
use log::kv::Source;
use log::kv::Value;
use log::kv::VisitSource;
use logforth::append::Filtered;
use logforth::bridge::log::LogBridge;
use logforth::bridge::log::log;
use logforth::clock::Clock;
use logforth::filter::Filter;
use logforth::filter::LevelFilter;
use logforth::filter::rustlog::RustLogFilterBuilder;
use logforth::kv::ValueOwned;
use logforth::kv::ValueView;
use logforth::record::Level;
use serde::Serialize;
use tests_integration::RecordingAppender;

fn recording_bridge(filter: impl Filter) -> (LogBridge, RecordingAppender) {
    let appender = RecordingAppender::default();
    let logger = logforth::builder()
        .filter(filter)
        .append(appender.clone())
        .build();
    (LogBridge::from(logger), appender)
}

#[test]
fn bridge_uses_the_logger_clock() {
    #[derive(Debug)]
    struct FixedClock;

    impl Clock for FixedClock {
        fn now(&self) -> SystemTime {
            SystemTime::UNIX_EPOCH
        }
    }

    let sink = RecordingAppender::default();
    let logger = logforth::builder()
        .clock(FixedClock)
        .append(sink.clone())
        .build();
    LogBridge::from(logger).log(&log::Record::builder().build());
    sink.events()[0]
        .record
        .with(|r| assert_eq!(r.time(), SystemTime::UNIX_EPOCH));
}

#[test]
fn max_level_and_enabled_reflect_appender_filters() {
    struct CountingSource(Cell<usize>);

    impl Source for CountingSource {
        fn visit<'a>(&'a self, _: &mut dyn VisitSource<'a>) -> Result<(), log::kv::Error> {
            self.0.set(self.0.get() + 1);
            Ok(())
        }
    }

    let noop = LogBridge::default();
    assert_eq!(noop.max_level(), log::LevelFilter::Off);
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
        .append(Filtered::new(appender.clone()).filter(LevelFilter::Equal(Level::Debug)))
        .append(Filtered::new(appender.clone()).filter(LevelFilter::Equal(Level::Info)))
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
    assert_eq!(appender.messages(), ["bridge"]);
}

#[test]
fn bridge_maps_target_to_module_path_and_preserves_file_and_line() {
    let filter = RustLogFilterBuilder::from_spec("info,my_app::query=warn")
        .unwrap()
        .build();
    let (bridge, appender) = recording_bridge(filter);
    let target = String::from("app");
    bridge.log(
        &log::Record::builder()
            .level(log::Level::Info)
            .module_path_static(Some("app"))
            .file_static(Some("src/main.rs"))
            .line(Some(42))
            .target(&target)
            .build(),
    );
    appender.events()[0].record.with(|r| {
        assert_eq!(r.module_path_static(), Some("app"));
        assert_eq!(r.file_static(), Some("src/main.rs"));
        assert_eq!(r.line(), Some(42));
        assert!(r.key_values().is_empty());
    });

    let module = String::from("my_app::query");
    let file = String::from("src/query.rs");
    let fields = [
        ("log.target", "my_app::query"),
        ("logforth.log_target", "my_app::query"),
    ];
    for (module, target, extra, expected_target) in [
        (Some(module.as_str()), "app", false, Some("app")),
        (Some(module.as_str()), "app", true, Some("app")),
        (Some(module.as_str()), "", false, None),
        (None, "app", false, Some("app")),
        (None, "", false, None),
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
            assert_eq!(r.module_path(), expected_target);
            assert_eq!(r.module_path_static(), None);
            assert_eq!(r.file(), Some(file.as_str()));
            assert_eq!(r.file_static(), None);
            assert_eq!(r.line(), Some(8));
            let mut pairs = r.key_values().iter().map(|(k, v)| (k.as_str(), v.to_str()));
            if extra {
                for (key, value) in fields {
                    assert_eq!(pairs.next(), Some((key, Some(value))));
                }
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
        .key_values(&[("log.target", "app"), ("logforth.log_target", "app")]);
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
    let error = std::io::Error::other("offline");
    let fields = [
        (Key::from_str_static("null"), Value::null()),
        (Key::from_str_static("flag"), Value::from(true)),
        (Key::from_str_static("unsigned"), Value::from(u64::MAX)),
        (Key::from_str_static("signed"), Value::from(-9_i64)),
        (
            Key::from_str_static("wide_unsigned"),
            Value::from(u128::MAX),
        ),
        (Key::from_str_static("wide_signed"), Value::from(i128::MIN)),
        (Key::from_str_static("float"), Value::from(1.25)),
        (Key::from_str_static("character"), Value::from('界')),
        (Key::from_str_static("borrowed"), Value::from(&text[..6])),
        (Key::from_str(&dynamic_key), Value::from(&text)),
        (Key::from_str_static("debug"), Value::from_debug(&["x"])),
        (
            Key::from_str_static("display"),
            Value::from_display(&"job 7"),
        ),
        (Key::from_str_static("error"), Value::from_dyn_error(&error)),
        (Key::from_str_static("tree"), Value::from_serde(&tree)),
    ];
    bridge.log(
        &log::Record::builder()
            .level(log::Level::Info)
            .args(format_args!("structured"))
            .key_values(&fields)
            .build(),
    );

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
fn dynamic_key_and_serialized_string_survive_the_source() {
    struct Job {
        key: String,
        id: u32,
    }

    impl Serialize for Job {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.serialize_str(&format!("job {}", self.id))
        }
    }

    impl Source for Job {
        fn visit<'a>(&'a self, visitor: &mut dyn VisitSource<'a>) -> Result<(), log::kv::Error> {
            visitor.visit_pair(Key::from_str(&self.key), Value::from_serde(self))
        }
    }

    let (bridge, appender) = recording_bridge(LevelFilter::All);
    bridge.log(
        &log::Record::builder()
            .key_values(&Job {
                key: String::from("active_job"),
                id: 42,
            })
            .build(),
    );
    appender.events()[0].record.with(|r| {
        assert_eq!(
            r.key_values().get("active_job").unwrap().to_str(),
            Some("job 42")
        );
    });
}

#[test]
fn fallible_kv_source_and_failing_serde_never_panic() {
    struct PartialSource;

    impl Source for PartialSource {
        fn visit<'a>(&'a self, visitor: &mut dyn VisitSource<'a>) -> Result<(), log::kv::Error> {
            visitor.visit_pair("first".into(), Value::from(7_u64))?;
            Err(log::kv::Error::msg("boom"))
        }
    }

    struct FailingSerialize;

    impl Serialize for FailingSerialize {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("cannot serialize"))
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
        assert_eq!(r.module_path(), Some("audit"));
        assert_eq!(fields.get("first").unwrap().to_u64(), Some(7));
    });

    bridge.log(
        &log::Record::builder()
            .key_values(&[("failure", Value::from_serde(&FailingSerialize))])
            .build(),
    );
    appender.events()[1].record.with(|r| {
        let failure = r.key_values().get("failure").unwrap().to_str().unwrap();
        assert!(failure.starts_with("<serde error:"));
        assert!(failure.contains("cannot serialize"));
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
    assert_eq!(appender.messages(), ["visible"]);
    let err = LogBridge::default().try_install().unwrap_err();
    assert!(err.source().unwrap().is::<log::SetLoggerError>());
    assert_eq!(log::max_level(), log::LevelFilter::Info);
}
