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

use log::Log as _;
use log::kv::Key;
use log::kv::Source;
use log::kv::Value;
use log::kv::VisitSource;
use logforth::append::Filtered;
use logforth::bridge::log::LogBridge;
use logforth::bridge::log::log;
use logforth::filter::Filter;
use logforth::filter::LevelFilter;
use logforth::filter::rustlog::RustLogFilterBuilder;
use logforth::kv::ValueOwned;
use logforth::kv::ValueView;
use logforth::record::Level;
use serde::Serialize;
use tests_integration::RecordingAppender;
use tests_integration::run_test_in_subprocess;

fn recording_bridge(filter: impl Filter) -> (LogBridge, RecordingAppender) {
    let appender = RecordingAppender::default();
    let logger = logforth::builder()
        .filter(filter)
        .append(appender.clone())
        .build();
    (LogBridge::from(logger), appender)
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
fn bridge_keeps_custom_targets_separate_from_source_and_attributes() {
    let (bridge, appender) = recording_bridge(LevelFilter::All);
    let target = String::from("app");
    bridge.log(
        &log::Record::builder()
            .level(log::Level::Info)
            .module_path_static(Some("app"))
            .file_static(Some("src/main.rs"))
            .line(Some(42))
            .target(&target)
            .args(format_args!("matching target"))
            .build(),
    );

    let file = String::from("src/query.rs");
    let fields = [
        ("event_name", "order"),
        ("log.target", "my_app::query"),
        ("logforth.log_target", "my_app::query"),
    ];
    let custom = String::from("audit");
    let mut source = log::Record::builder();
    source
        .level(log::Level::Info)
        .module_path(Some("my_app::query"))
        .file(Some(&file))
        .key_values(&fields);
    bridge.log(
        &source
            .target(&custom)
            .args(format_args!("overridden"))
            .build(),
    );
    bridge.log(&source.target("").args(format_args!("empty target")).build());
    drop(custom);
    let events = appender.events();
    let matching = events[0].record.as_record();
    assert_eq!(matching.event_name(), None);
    assert_eq!(matching.module_path_static(), Some("app"));
    assert_eq!(matching.file_static(), Some("src/main.rs"));
    assert_eq!(matching.line(), Some(42));
    assert!(matching.attributes().is_empty());

    let overridden = events[1].record.as_record();
    assert_eq!(overridden.event_name(), Some("audit"));
    assert_eq!(overridden.event_name_static(), None);
    assert_eq!(overridden.module_path(), Some("my_app::query"));
    assert_eq!(overridden.module_path_static(), None);
    assert_eq!(overridden.file(), Some(file.as_str()));
    assert_eq!(overridden.file_static(), None);
    let attrs: Vec<_> = overridden
        .attributes()
        .iter()
        .map(|(k, v)| (k.as_str(), v.to_str().unwrap()))
        .collect();
    assert_eq!(attrs, fields);
    let empty = events[2].record.as_record();
    assert_eq!(empty.module_path(), Some("my_app::query"));
    assert_eq!(empty.event_name(), None);
}

#[test]
fn bridge_routes_library_targets_and_source_modules_through_one_filter() {
    let filter = RustLogFilterBuilder::from_spec(
        "off,cache2=off,cache2::lifecycle=debug,opendal=debug,opendal::services::http=off",
    )
    .unwrap()
    .build();
    let (bridge, appender) = recording_bridge(filter);
    for (module, target, message) in [
        ("cache2::cache", "cache2::lifecycle", "cache opened"),
        ("cache2::cache", "cache2::cache", "cache lookup"),
        (
            "opendal_layer_logging",
            "opendal::services::http",
            "request",
        ),
        ("opendal_layer_logging", "", "missing target"),
        ("opendal_layer_logging", "other", "custom target"),
    ] {
        let args = format_args!("{message}");
        let record = log::Record::builder()
            .level(log::Level::Debug)
            .module_path_static(Some(module))
            .target(target)
            .args(args)
            .build();
        assert!(bridge.enabled(record.metadata()));
        bridge.log(&record);
    }
    assert_eq!(
        appender.messages(),
        ["cache opened", "missing target", "custom target"]
    );
    let events = appender.events();
    let opened = events[0].record.as_record();
    assert_eq!(opened.module_path_static(), Some("cache2::cache"));
    assert_eq!(opened.event_name(), Some("cache2::lifecycle"));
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

    let events = appender.events();
    let r = events[0].record.as_record();
    let fields = r.attributes();
    let field = |name: &str| fields.get(name).unwrap();
    assert!(field("null").is_none());
    assert_eq!(field("flag").to_bool(), Some(true));
    assert!(matches!(field("unsigned").view(), ValueView::U64(u64::MAX)));
    assert!(matches!(field("signed").view(), ValueView::I64(-9)));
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
    let events = appender.events();
    let r = events[0].record.as_record();
    assert_eq!(
        r.attributes().get("active_job").unwrap().to_str(),
        Some("job 42")
    );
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
    let events = appender.events();
    let r = events[0].record.as_record();
    let fields = r.attributes();
    assert_eq!(r.module_path(), None);
    assert_eq!(r.event_name(), Some("audit"));
    assert_eq!(fields.get("first").unwrap().to_u64(), Some(7));

    bridge.log(
        &log::Record::builder()
            .key_values(&[("failure", Value::from_serde(&FailingSerialize))])
            .build(),
    );
    let events = appender.events();
    let r = events[1].record.as_record();
    let failure = r.attributes().get("failure").unwrap().to_str().unwrap();
    assert!(failure.starts_with("<serde error:"));
    assert!(failure.contains("cannot serialize"));
}

#[test]
fn child_global_try_install_sets_max_level_and_preserves_it_on_duplicate_install() {
    const CHILD: &str = "LOGFORTH_TEST_BRIDGE_INSTALL_CHILD";
    if std::env::var_os(CHILD).is_none() {
        run_test_in_subprocess(
            "log::child_global_try_install_sets_max_level_and_preserves_it_on_duplicate_install",
            |cmd| {
                cmd.env(CHILD, "1");
            },
        );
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
