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

use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use logforth_core::Logger;
use logforth_core::append::Append;
use logforth_core::append::Filtered;
use logforth_core::append::WithContext;
use logforth_core::builder;
use logforth_core::context::Context;
use logforth_core::context::ContextFields;
use logforth_core::context::ThreadLocalContext;
use logforth_core::filter::Filter;
use logforth_core::filter::FilterResult;
use logforth_core::filter::LevelFilter;
use logforth_core::filter::LevelHint;
use logforth_core::kv::Key;
use logforth_core::kv::Value;
use logforth_core::record::Level;
use logforth_core::record::Message;
use logforth_core::record::Record;
use logforth_core::record::RecordBuilder;
use tests_integration::FailingAppender;
use tests_integration::RecordingAppender;
use tests_integration::RecordingErrorSink;

fn log(logger: &Logger, level: Level, message: &'static str) {
    let record = RecordBuilder::now()
        .level(level)
        .message(Message::new(message))
        .build();
    logger.log(&record);
}

#[test]
fn disabled_loggers_skip_derived_fields() {
    let disabled = builder()
        .filter(LevelFilter::Off)
        .append(RecordingAppender::default())
        .build();
    for logger in [Logger::noop(), builder().build(), disabled] {
        let fields = std::iter::once_with(|| -> (&'static str, bool) {
            panic!("a disabled logger evaluated its fields")
        });
        let derived = logger
            .with_context(ThreadLocalContext::new())
            .with_fields(fields);
        assert!(derived.level_mask().is_empty());
    }
}

#[test]
fn logger_level_mask_intersects_pipeline_filters_and_appenders() {
    let disjoint = RecordingAppender::default();
    let pipeline = || {
        builder()
            .filter(LevelFilter::MoreSevereEqual(Level::Error))
            .append(Filtered::new(disjoint.clone()).filter(LevelFilter::Equal(Level::Debug)))
    };

    let sink = RecordingAppender::default();
    let logger = pipeline().append(sink.clone()).build();
    assert_eq!(
        logger.level_mask(),
        LevelFilter::MoreSevereEqual(Level::Error).level_mask()
    );
    let disabled = pipeline().build();
    assert!(disabled.level_mask().is_empty());

    for level in [Level::Debug, Level::Error] {
        let record = RecordBuilder::now().level(level).build();
        logger.log(&record);
        disabled.log(&record);
    }
    let events = sink.events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].record.as_record().level(), Level::Error);
    assert!(disjoint.events().is_empty());
}

#[test]
fn derived_handles_inherit_ordered_context_and_isolate_siblings() {
    let sink = RecordingAppender::default();
    let base = builder()
        .context(ContextFields::new([("service", "api")]))
        .append(sink.clone())
        .build();
    let parent = base.with_context(ContextFields::new([("tenant", "acme")]));
    let first = parent.with_fields([("request", "first")]);
    let second = parent.with_fields([("request", "second")]);

    let attrs = [(Key::new("request"), Value::static_str("callsite"))];
    let record = RecordBuilder::now()
        .level(Level::Info)
        .attributes(&attrs)
        .message(Message::new("first request"))
        .build();
    first.log(&record);
    log(&second, Level::Info, "second request");
    log(&parent, Level::Info, "parent");

    let events = sink.events();
    let inherited = [
        ("service".to_owned(), "api".to_owned()),
        ("tenant".to_owned(), "acme".to_owned()),
    ];
    assert_eq!(events.len(), 3);
    for (event, request) in events.iter().zip(["first", "second"]) {
        let mut expected = inherited.to_vec();
        expected.push(("request".to_owned(), request.to_owned()));
        assert_eq!(event.context, expected);
    }
    assert_eq!(events[2].context, inherited);
    let record = events[0].record.as_record();
    assert_eq!(
        record.attributes().get("request").and_then(Value::to_str),
        Some("callsite")
    );
}

#[test]
fn pipeline_filters_and_context_apply_to_all_outputs_in_registration_order() {
    let first = RecordingAppender::default();
    let second = RecordingAppender::default();
    let logger = builder()
        .append(first.clone())
        .context(ContextFields::new([("first_ctx", "1")]))
        .filter(LevelFilter::MoreSevereEqual(Level::Info))
        .append(second.clone())
        .fields([("region", "us-east")])
        .context(ContextFields::new([("second_ctx", "2")]))
        .filter(LevelFilter::NotEqual(Level::Warn))
        .build();

    log(&logger, Level::Debug, "dropped-debug");
    log(&logger, Level::Warn, "dropped-warn");
    log(&logger, Level::Info, "accepted-info");

    assert_eq!(first.messages(), ["accepted-info"]);
    assert_eq!(second.messages(), ["accepted-info"]);
    assert_eq!(
        first.events()[0].context,
        [
            ("first_ctx".to_owned(), "1".to_owned()),
            ("region".to_owned(), "us-east".to_owned()),
            ("second_ctx".to_owned(), "2".to_owned()),
        ]
    );
    assert_eq!(second.events()[0].context, first.events()[0].context);
}

#[derive(Debug)]
struct SkipWarnings(AtomicUsize);

impl Filter for SkipWarnings {
    fn level_hint(&self, level: Level) -> LevelHint {
        LevelFilter::NotEqual(Level::Warn).level_hint(level)
    }

    fn filter(&self, record: &Record, ctx: &dyn Context) -> FilterResult {
        self.0.fetch_add(1, Ordering::Relaxed);
        LevelFilter::NotEqual(Level::Warn).filter(record, ctx)
    }
}

#[derive(Debug)]
struct SampledDebugPromoter;

impl Filter for SampledDebugPromoter {
    fn level_hint(&self, level: Level) -> LevelHint {
        if level == Level::Debug {
            LevelHint::MayAccept
        } else {
            LevelHint::MayDefer
        }
    }

    fn filter(&self, record: &Record, ctx: &dyn Context) -> FilterResult {
        if record.level() != Level::Debug {
            return FilterResult::Neutral;
        }

        let record_sampled = record
            .attributes()
            .get("sampled")
            .and_then(Value::to_bool)
            .unwrap_or(false);
        let mut ctx_sampled = false;
        let _ = ctx.visit(&mut |k: Key, v: Value| {
            if k.as_str() == "sampled" && v.to_bool() == Some(true) {
                ctx_sampled = true;
            }
            Ok(())
        });

        if record_sampled || ctx_sampled {
            FilterResult::Accept
        } else {
            FilterResult::Neutral
        }
    }
}

#[test]
fn pipeline_and_appender_filters_see_derived_fields() {
    let sink = RecordingAppender::default();
    let logger = builder()
        .filter(SampledDebugPromoter)
        .filter(LevelFilter::Off)
        .append(
            Filtered::new(sink.clone())
                .filter(SampledDebugPromoter)
                .filter(LevelFilter::Off),
        )
        .build();
    let sampled = logger.with_fields([("sampled", true)]);
    log(&logger, Level::Debug, "unsampled");
    log(&sampled, Level::Debug, "sampled");
    assert_eq!(sink.messages(), ["sampled"]);
}

#[test]
fn appender_context_is_visible_only_inside_the_wrapper() {
    let inside = RecordingAppender::default();
    let outside = RecordingAppender::default();
    let sibling = RecordingAppender::default();
    let sampled = ContextFields::new([("sampled", true)]);
    let logger = builder()
        .append(
            WithContext::new(
                Filtered::new(inside.clone())
                    .filter(SampledDebugPromoter)
                    .filter(LevelFilter::Off),
            )
            .context(sampled.clone())
            .fields([("destination", "alerts")]),
        )
        .append(
            Filtered::new(WithContext::new(outside.clone()).context(sampled))
                .filter(SampledDebugPromoter)
                .filter(LevelFilter::Off),
        )
        .append(sibling.clone())
        .build();

    log(&logger, Level::Debug, "scoped");
    assert_eq!(inside.messages(), ["scoped"]);
    assert_eq!(
        inside.events()[0].context,
        [
            ("sampled".to_owned(), "true".to_owned()),
            ("destination".to_owned(), "alerts".to_owned()),
        ]
    );
    assert!(outside.messages().is_empty());
    assert_eq!(sibling.messages(), ["scoped"]);
    assert!(sibling.events()[0].context.is_empty());
}

#[test]
fn disabled_branches_skip_filters_and_sampled_records_bypass_thresholds() {
    let counting = Arc::new(SkipWarnings(AtomicUsize::new(0)));
    let narrowed_sink = RecordingAppender::default();
    let promoted_sink = RecordingAppender::default();

    let logger = builder()
        .append(
            Filtered::new(narrowed_sink.clone())
                .filter(LevelFilter::MoreSevereEqual(Level::Info))
                .filter(counting.clone()),
        )
        .append(
            WithContext::new(
                Filtered::new(promoted_sink.clone())
                    .filter(SampledDebugPromoter)
                    .filter(LevelFilter::MoreSevereEqual(Level::Error)),
            )
            .context(ThreadLocalContext::default()),
        )
        .build();

    for level in [Level::Trace, Level::Warn, Level::Debug] {
        logger.log(&RecordBuilder::now().level(level).build());
    }
    let attrs = [(Key::new("sampled"), Value::bool(true))];
    let record = RecordBuilder::now()
        .level(Level::Debug)
        .attributes(&attrs)
        .message(Message::new("sampled-debug"))
        .build();
    logger.log(&record);
    {
        let _scope = ThreadLocalContext::scope([("sampled", true)]);
        log(&logger, Level::Debug, "scoped-debug");
    }
    log(&logger, Level::Debug, "outside-scope");
    assert_eq!(counting.0.load(Ordering::Relaxed), 0);

    log(&logger, Level::Info, "info-msg");
    log(&logger, Level::Error, "error-msg");
    assert_eq!(counting.0.load(Ordering::Relaxed), 2);
    assert_eq!(narrowed_sink.messages(), ["info-msg", "error-msg"]);
    assert_eq!(
        promoted_sink.messages(),
        ["sampled-debug", "scoped-debug", "error-msg"]
    );
}

#[test]
fn error_routing_isolates_failing_appenders_across_branches() {
    let replaced_errors = RecordingErrorSink::default();
    let errors = RecordingErrorSink::default();
    let healthy_sibling = RecordingAppender::default();
    let healthy_trailing = RecordingAppender::default();

    let logger = builder()
        .error_sink(replaced_errors.clone())
        .append(FailingAppender::new("primary disk full"))
        .append(healthy_sibling.clone())
        .append(FailingAppender::new("network error"))
        .append(healthy_trailing.clone())
        .error_sink(errors.clone())
        .build();

    log(&logger, Level::Info, "event-1");

    assert_eq!(healthy_sibling.messages(), ["event-1"]);
    assert_eq!(healthy_trailing.messages(), ["event-1"]);

    assert!(replaced_errors.errors().is_empty());
    let reports = errors.errors();
    assert_eq!(reports.len(), 2);
    assert!(reports[0].contains("primary disk full"));
    assert!(reports[1].contains("network error"));
}

#[test]
fn shared_appenders_forward_their_level_restrictions() {
    static ERRORS: LevelFilter = LevelFilter::MoreSevereEqual(Level::Error);
    let filter: Box<dyn Filter> = Box::new(&ERRORS);
    let sink = RecordingAppender::default();
    let appender: Arc<dyn Append> = Arc::new(Filtered::new(sink.clone()).filter(filter));
    let logger = builder().append(appender).build();

    assert_eq!(logger.level_mask(), ERRORS.level_mask());
    log(&logger, Level::Warn, "excluded");
    log(&logger, Level::Error, "delivered");
    assert_eq!(sink.messages(), ["delivered"]);
}
