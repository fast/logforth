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

use std::error::Error as _;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use logforth::LoggerBuilder;
use logforth::context::Context;
use logforth::filter::Filter;
use logforth::filter::FilterResult;
use logforth::filter::LevelFilter;
use logforth::filter::LevelHint;
use logforth::filter::rustlog::DEFAULT_FILTER_ENV;
use logforth::filter::rustlog::RustLogFilter;
use logforth::filter::rustlog::RustLogFilterBuilder;
use logforth::kv::Key;
use logforth::kv::Value;
use logforth::record::Level;
use logforth::record::Message;
use logforth::record::Record;
use logforth::record::RecordBuilder;
use tests_integration::RecordingAppender;
use tests_integration::run_test_in_subprocess;

const EMPTY_BUILDER: RustLogFilterBuilder = RustLogFilterBuilder::new();

fn accepts(filter: &RustLogFilter, level: Level, module: Option<&str>) -> bool {
    let record = RecordBuilder::now()
        .level(level)
        .module_path(module)
        .build();
    filter.filter(&record, &()) != FilterResult::Reject
}

#[test]
fn empty_and_whitespace_builders_default_to_error_while_prefix_only_silences_unmatched() {
    for filter in [
        EMPTY_BUILDER.clone().build(),
        RustLogFilterBuilder::default().build(),
        RustLogFilterBuilder::from_spec("").unwrap().build(),
        RustLogFilterBuilder::from_spec("  ,  , ").unwrap().build(),
        "".parse::<RustLogFilter>().unwrap(),
        RustLogFilter::try_from("   ").unwrap(),
    ] {
        for module in [None, Some(""), Some("any_crate::sub")] {
            assert!(!accepts(&filter, Level::Warn4, module));
            assert!(accepts(&filter, Level::Error, module));
            assert!(accepts(&filter, Level::Fatal4, module));
        }
    }

    // Prefix-only specification leaves unmatched modules silent (`Off`), even at `Fatal4`.
    let prefix_only: RustLogFilter = "my_app=debug".parse().unwrap();
    assert!(accepts(&prefix_only, Level::Debug, Some("my_app::worker")));
    assert!(!accepts(
        &prefix_only,
        Level::Trace4,
        Some("my_app::worker")
    ));
    assert!(!accepts(&prefix_only, Level::Fatal4, Some("other_crate")));
    assert!(!accepts(&prefix_only, Level::Fatal4, None));

    // `From<LevelFilter>` preserves arbitrary `LevelFilter` predicates (such as `Equal`).
    let exact_info = RustLogFilter::from(LevelFilter::Equal(Level::Info));
    assert!(!accepts(&exact_info, Level::Debug, Some("app")));
    assert!(accepts(&exact_info, Level::Info, Some("app")));
    assert!(!accepts(&exact_info, Level::Error, Some("app")));
}

#[test]
fn directive_syntax_supports_all_twenty_four_levels_pseudo_levels_and_last_write_wins() {
    for (idx, level) in Level::ALL.into_iter().enumerate() {
        let mixed_case: String = level
            .name()
            .chars()
            .enumerate()
            .map(|(i, c)| {
                if i % 2 == 0 {
                    c.to_ascii_lowercase()
                } else {
                    c
                }
            })
            .collect();

        let filter: RustLogFilter = mixed_case.parse().unwrap();
        for (cand_idx, candidate) in Level::ALL.into_iter().enumerate() {
            assert_eq!(
                accepts(&filter, candidate, Some("app")),
                cand_idx >= idx,
                "failed for spec {mixed_case} on candidate {candidate}"
            );
        }
    }

    let all_filter: RustLogFilter = "aLl".parse().unwrap();
    let off_filter: RustLogFilter = "oFf".parse().unwrap();
    for level in Level::ALL {
        assert!(accepts(&all_filter, level, Some("app")));
        assert!(!accepts(&off_filter, level, Some("app")));
    }

    // Bare `prefix` and `prefix=` enable `All`, `=level` and `=` set fallback, whitespace is
    // trimmed, and later duplicates win.
    let builder = RustLogFilterBuilder::from_spec(
        " info , = warn , bare_mod , eq_empty = , dup = debug , dup = error2 ",
    )
    .unwrap();
    let layered = builder.build();

    assert!(!accepts(&layered, Level::Info4, Some("unmatched")));
    assert!(accepts(&layered, Level::Warn, Some("unmatched")));
    assert!(accepts(&layered, Level::Trace, Some("bare_mod::child")));
    assert!(accepts(&layered, Level::Trace, Some("eq_empty::child")));
    assert!(!accepts(&layered, Level::Error, Some("dup::child")));
    assert!(accepts(&layered, Level::Error2, Some("dup::child")));

    let eq_all = RustLogFilterBuilder::from_spec(" = , quiet = error ")
        .unwrap()
        .build();
    assert!(accepts(&eq_all, Level::Trace, Some("unmatched")));
    assert!(!accepts(&eq_all, Level::Warn, Some("quiet::sub")));
    assert!(accepts(&eq_all, Level::Error, Some("quiet::sub")));

    // Empty prefix in `Builder::prefix` normalizes to `fallback`, so later calls in either order
    // override cleanly without leaving a shadowing `""` prefix entry.
    let prefix_then_fallback = RustLogFilterBuilder::new()
        .prefix("", LevelFilter::All)
        .fallback(LevelFilter::MoreSevereEqual(Level::Warn))
        .build();
    assert!(!accepts(&prefix_then_fallback, Level::Info, Some("app")));
    assert!(accepts(&prefix_then_fallback, Level::Warn, Some("app")));

    let fallback_then_prefix = RustLogFilterBuilder::new()
        .fallback(LevelFilter::MoreSevereEqual(Level::Error))
        .prefix("", LevelFilter::MoreSevereEqual(Level::Debug))
        .build();
    assert!(accepts(&fallback_then_prefix, Level::Debug, Some("app")));
    assert!(!accepts(&fallback_then_prefix, Level::Trace, Some("app")));

    // Post-editing a parsed builder overrides specific prefixes and fallback cleanly.
    let post_edited_builder = RustLogFilterBuilder::from_spec("debug,hyper=trace").unwrap();
    let post_edited = post_edited_builder
        .prefix("hyper", LevelFilter::MoreSevereEqual(Level::Warn))
        .build();
    assert!(accepts(&post_edited, Level::Debug, Some("my_app")));
    assert!(!accepts(&post_edited, Level::Info, Some("hyper::client")));
    assert!(accepts(&post_edited, Level::Warn, Some("hyper::client")));
}

#[test]
fn longest_prefix_wins_and_subtree_overrides_narrow_or_widen_parent_rules() {
    let sink = RecordingAppender::default();
    let builder = RustLogFilterBuilder::from_spec(
        "error,app=info,app::db=warn,app::db::pool=trace,app::noisy=off",
    )
    .unwrap();
    let filter = builder.build();
    let logger = LoggerBuilder::new()
        .filter(filter)
        .append(sink.clone())
        .build();

    let cases = [
        ("other", Level::Warn),
        ("other", Level::Error),
        ("app", Level::Debug),
        ("app", Level::Info),
        ("app::db", Level::Info),
        ("app::db", Level::Warn),
        ("app::db::pool::conn", Level::Trace),
        ("app::noisy::inner", Level::Fatal4),
    ];

    for (module, level) in cases {
        logger.log(
            &RecordBuilder::now()
                .level(level)
                .module_path(Some(module))
                .message(Message::from_args(format_args!("{module}:{level}")))
                .build(),
        );
    }

    assert_eq!(
        sink.messages(),
        [
            "other:ERROR",
            "app:INFO",
            "app::db:WARN",
            "app::db::pool::conn:TRACE",
        ]
    );
}

#[derive(Debug)]
struct CountingDownstreamFilter {
    calls: AtomicUsize,
}

impl Filter for CountingDownstreamFilter {
    fn level_hint(&self, _: Level) -> LevelHint {
        LevelHint::MayDefer
    }

    fn filter(&self, record: &Record, _: &dyn Context) -> FilterResult {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if record
            .message()
            .is_some_and(|message| message.to_string() == "reject-downstream")
        {
            FilterResult::Reject
        } else {
            FilterResult::Neutral
        }
    }
}

#[test]
fn prunes_disabled_levels_and_preserves_downstream_filters() {
    let downstream = Arc::new(CountingDownstreamFilter {
        calls: AtomicUsize::new(0),
    });
    let sink = RecordingAppender::default();

    let builder = RustLogFilterBuilder::from_spec("warn,app::sub=info").unwrap();
    let filter = builder.build();
    let logger = LoggerBuilder::new()
        .filter(filter)
        .filter(downstream.clone())
        .append(sink.clone())
        .build();

    assert!(!logger.level_mask().contains(Level::Debug4));
    assert!(logger.level_mask().contains(Level::Info));
    assert!(logger.level_mask().contains(Level::Error));

    logger.log(
        &RecordBuilder::now()
            .level(Level::Debug)
            .module_path_static("app::sub")
            .message(Message::new("pruned"))
            .build(),
    );
    assert_eq!(downstream.calls.load(Ordering::Relaxed), 0);

    // All prefixes allow Error, so the downstream filter decides which records pass.
    logger.log(
        &RecordBuilder::now()
            .level(Level::Error)
            .module_path_static("unmatched")
            .message(Message::new("reject-downstream"))
            .build(),
    );
    logger.log(
        &RecordBuilder::now()
            .level(Level::Error)
            .module_path_static("unmatched")
            .message(Message::new("keep-downstream"))
            .build(),
    );

    assert_eq!(downstream.calls.load(Ordering::Relaxed), 2);
    assert_eq!(sink.messages(), ["keep-downstream"]);
}

#[test]
fn event_and_module_prefixes_compete_by_length_and_require_agreement_on_ties() {
    use logforth_core::filter::FilterResult::Neutral;
    use logforth_core::filter::FilterResult::Reject;

    let filter: RustLogFilter =
        "warn,app=off,app::db=debug,billing=off,billing.paid=info,metrics=warn"
            .parse()
            .unwrap();
    for (module, name, level, expected) in [
        (Some("app::db"), "billing.paid", Level::Debug, Reject),
        (Some("app::db"), "billing.retry", Level::Fatal, Reject),
        (Some("billing"), "app::db", Level::Fatal, Reject),
        (Some("app::db"), "metrics.cpu", Level::Info, Reject),
        (Some("app::db"), "metrics.cpu", Level::Warn, Neutral),
        (Some("app::db"), "app", Level::Debug, Neutral),
        (Some("app::db"), "other", Level::Debug, Neutral),
        (None, "billing.paid", Level::Info, Neutral),
        (None, "other", Level::Info, Reject),
        (None, "other", Level::Warn, Neutral),
    ] {
        let record = RecordBuilder::now()
            .event_name(Some(name))
            .module_path(module)
            .level(level)
            .build();
        assert_eq!(filter.filter(&record, &()), expected, "{record:?}");
    }
}

#[test]
fn named_events_can_enable_a_level_excluded_by_the_fallback() {
    let sink = RecordingAppender::default();
    let filter: RustLogFilter = "off,cache2::lifecycle=debug".parse().unwrap();
    let logger = LoggerBuilder::new()
        .filter(filter)
        .append(sink.clone())
        .build();
    assert!(!logger.level_mask().contains(Level::Trace));
    logforth_core::debug!(logger, name: "cache2::lifecycle", "opened");
    logforth_core::debug!(logger, ["event_name" = "cache2::lifecycle"], "ignored");
    assert_eq!(sink.messages(), ["opened"]);
}

#[test]
fn prefixes_use_module_path_and_ignore_application_target_fields() {
    let filter = RustLogFilterBuilder::from_spec("info,custom::audit=trace,app::quiet=error")
        .unwrap()
        .build();
    for key in ["event_name", "target", "log.target", "logforth.log_target"] {
        let fields = [(Key::new(key), Value::static_str("custom::audit"))];
        for (module, level, expected) in [
            (
                Some("custom::audit::db"),
                Level::Trace,
                FilterResult::Neutral,
            ),
            (Some("app::quiet"), Level::Warn, FilterResult::Reject),
            (None, Level::Info, FilterResult::Neutral),
            (None, Level::Debug, FilterResult::Reject),
            (Some(""), Level::Info, FilterResult::Neutral),
            (Some(""), Level::Debug, FilterResult::Reject),
        ] {
            let record = RecordBuilder::now()
                .level(level)
                .module_path(module)
                .attributes(&fields)
                .build();
            assert_eq!(filter.filter(&record, &()), expected);
        }
    }
}

#[test]
fn malformed_directives_fail_fast_on_first_error() {
    for bad_spec in [
        "=not_a_level",
        "==",
        "a=b=c",
        "a==",
        "crate1=not_a_level",
        "ok=info,first=bad_one,second=bad=two",
    ] {
        assert!(
            RustLogFilterBuilder::from_spec(bad_spec).is_err(),
            "expected error for malformed spec {bad_spec:?}"
        );
    }
}

const CHILD_MODE_ENV: &str = "LOGFORTH_TEST_RUSTLOG_CHILD_MODE";
const CUSTOM_LOG_ENV: &str = "LOGFORTH_TEST_CUSTOM_LOG";

#[test]
fn from_env_and_from_default_env_handle_unset_set_and_non_utf8_in_isolated_subprocesses() {
    if let Ok(mode) = std::env::var(CHILD_MODE_ENV) {
        match mode.as_str() {
            "unset" => {
                let default_env = RustLogFilterBuilder::from_default_env().unwrap().build();
                assert!(!accepts(&default_env, Level::Warn, Some("app")));
                assert!(accepts(&default_env, Level::Error, Some("app")));

                let fallback_env = RustLogFilterBuilder::from_default_env_or("debug")
                    .unwrap()
                    .build();
                assert!(accepts(&fallback_env, Level::Debug, Some("app")));
                assert!(!accepts(&fallback_env, Level::Trace, Some("app")));
            }
            "set" => {
                let from_default = RustLogFilterBuilder::from_default_env_or("error")
                    .unwrap()
                    .build();
                assert!(accepts(&from_default, Level::Trace, Some("my_srv::api")));
                assert!(!accepts(&from_default, Level::Info, Some("other")));

                let from_custom = RustLogFilterBuilder::from_env_or(CUSTOM_LOG_ENV, "error")
                    .unwrap()
                    .build();
                assert!(accepts(&from_custom, Level::Info2, Some("custom_mod")));
                assert!(!accepts(&from_custom, Level::Info, Some("custom_mod")));
            }
            "non_utf8" => {
                let err = RustLogFilterBuilder::from_env(CUSTOM_LOG_ENV).unwrap_err();
                assert!(err.source().unwrap().is::<std::env::VarError>());
            }
            other => panic!("unknown child mode: {other}"),
        }
        return;
    }

    let test_name = "rustlog::from_env_and_from_default_env_handle_unset_set_and_non_utf8_in_isolated_subprocesses";

    run_test_in_subprocess(test_name, |cmd| {
        cmd.env(CHILD_MODE_ENV, "unset")
            .env_remove(DEFAULT_FILTER_ENV)
            .env_remove(CUSTOM_LOG_ENV);
    });

    run_test_in_subprocess(test_name, |cmd| {
        cmd.env(CHILD_MODE_ENV, "set")
            .env(DEFAULT_FILTER_ENV, "my_srv=trace")
            .env(CUSTOM_LOG_ENV, "custom_mod=info2");
    });

    #[cfg(unix)]
    {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt as _;

        run_test_in_subprocess(test_name, |cmd| {
            cmd.env(CHILD_MODE_ENV, "non_utf8")
                .env(CUSTOM_LOG_ENV, OsStr::from_bytes(b"\xff\xfe"));
        });
    }
}
