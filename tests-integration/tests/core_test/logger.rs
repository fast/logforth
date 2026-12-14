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

use std::io::Write as _;
use std::sync::Arc;
use std::sync::LazyLock;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::SystemTime;

use logforth_core::Logger;
use logforth_core::append::Append;
use logforth_core::append::Filtered;
use logforth_core::append::WithContext;
use logforth_core::builder;
use logforth_core::clock::Clock;
use logforth_core::clock::SystemClock;
use logforth_core::context::Context;
use logforth_core::context::ContextFields;
use logforth_core::context::ThreadLocalContext;
use logforth_core::error::BlackHoleErrorSink;
use logforth_core::error::Error;
use logforth_core::error::ErrorSink;
use logforth_core::filter::Filter;
use logforth_core::filter::FilterResult;
use logforth_core::filter::LevelFilter;
use logforth_core::filter::LevelHint;
use logforth_core::kv::Key;
use logforth_core::kv::KeyView;
use logforth_core::kv::Value;
use logforth_core::kv::ValueView;
use logforth_core::layout::Layout;
use logforth_core::record::Level;
use logforth_core::record::Record;
use logforth_core::record::RecordBuilder;
use tests_integration::FailingAppender;
use tests_integration::RecordingAppender;
use tests_integration::RecordingErrorSink;

const NOOP_LOGGER: Logger = Logger::noop();
const _BUILDER: RecordBuilder<'static> = RecordBuilder::new();

#[derive(Debug, Default)]
struct CountingClock(AtomicUsize);

impl Clock for CountingClock {
    fn now(&self) -> SystemTime {
        let tick = self.0.fetch_add(1, Ordering::Relaxed) + 1;
        SystemTime::UNIX_EPOCH + Duration::from_secs(tick as u64)
    }
}

#[test]
fn noop_and_disabled_levels_skip_the_clock() {
    let clock = Arc::new(CountingClock::default());
    let empty = builder().clock(clock.clone()).build();
    let warnings = builder()
        .clock(clock.clone())
        .filter(LevelFilter::MoreSevereEqual(Level::Warn))
        .append(RecordingAppender::default())
        .build();

    for logger in [Logger::noop(), empty, warnings] {
        logforth_core::info!(logger, "disabled");
    }
    assert_eq!(clock.0.load(Ordering::Relaxed), 0);
}

#[test]
fn derived_loggers_share_the_configured_clock() {
    static CLOCK: CountingClock = CountingClock(AtomicUsize::new(0));
    let clock: Box<dyn Clock> = Box::new(&CLOCK);
    let logger = builder()
        .clock(clock)
        .append(RecordingAppender::default())
        .build();
    let scoped = logger.with_fields([("tenant", "acme")]);

    assert_eq!(
        logger.clock().now(),
        SystemTime::UNIX_EPOCH + Duration::from_secs(1)
    );
    assert_eq!(
        scoped.clock().now(),
        SystemTime::UNIX_EPOCH + Duration::from_secs(2)
    );
}

#[test]
fn filters_and_appenders_share_one_timestamp_per_record() {
    #[derive(Debug, Default)]
    struct CaptureTimes(std::sync::Mutex<Vec<SystemTime>>);

    impl Filter for CaptureTimes {
        fn level_hint(&self, _: Level) -> LevelHint {
            LevelHint::MayDefer
        }

        fn filter(&self, record: &Record, _: &dyn Context) -> FilterResult {
            self.0.lock().unwrap().push(record.time());
            FilterResult::Neutral
        }
    }

    let clock = Arc::new(CountingClock::default());
    let filter = Arc::new(CaptureTimes::default());
    let first = RecordingAppender::default();
    let second = RecordingAppender::default();
    let logger = builder()
        .clock(clock.clone())
        .filter(filter.clone())
        .append(first.clone())
        .append(Filtered::new(second.clone()).filter(filter.clone()))
        .build();
    let scoped = logger.with_fields([("tenant", "acme")]);
    logforth_core::info!(logger, "started");
    assert_eq!(clock.0.load(Ordering::Relaxed), 1);

    let record = RecordBuilder::new().time(logger.clock().now()).build();
    assert_eq!(clock.0.load(Ordering::Relaxed), 2);
    logger.log(&record);
    scoped.log(&record);

    assert_eq!(clock.0.load(Ordering::Relaxed), 2);
    let times = [1, 2, 2].map(|s| SystemTime::UNIX_EPOCH + Duration::from_secs(s));
    assert_eq!(
        *filter.0.lock().unwrap(),
        times.into_iter().flat_map(|t| [t, t]).collect::<Vec<_>>()
    );
    for sink in [first, second] {
        let captured: Vec<_> = sink
            .events()
            .iter()
            .map(|event| event.record.with(|record| record.time()))
            .collect();
        assert_eq!(captured, times);
    }
}

#[test]
fn explicit_epoch_bypasses_the_clock() {
    let clock = Arc::new(CountingClock::default());
    let sink = RecordingAppender::default();
    let logger = builder().clock(clock.clone()).append(sink.clone()).build();
    let record = RecordBuilder::new().time(SystemTime::UNIX_EPOCH).build();
    logger.log(&record.to_builder().build());

    assert_eq!(clock.0.load(Ordering::Relaxed), 0);
    sink.events()[0].record.with(|record| {
        assert_eq!(record.time(), SystemTime::UNIX_EPOCH);
    });
}

#[test]
fn default_builder_samples_the_system_clock_once() {
    let logger = builder()
        .clock(SystemClock::new())
        .append(RecordingAppender::default())
        .build();
    let before = Logger::noop().clock().now();
    let record = RecordBuilder::new().build();
    let after = logger.clock().now();

    assert_eq!(record.time(), record.time());
    assert!((before..=after).contains(&record.time()));
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    assert!(record.time() > SystemTime::UNIX_EPOCH);
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    assert_eq!(record.time(), SystemTime::UNIX_EPOCH);
}

#[test]
fn noop_and_empty_loggers_do_not_dispatch_records() {
    let errors = RecordingErrorSink::default();
    let empty_logger = builder().error_sink(errors.clone()).build();
    let filter_only_logger = builder()
        .error_sink(errors.clone())
        .filter(LevelFilter::All)
        .build();

    let record = RecordBuilder::new()
        .level(Level::Fatal4)
        .message(format_args!("ignored"))
        .build();

    for logger in [
        NOOP_LOGGER,
        Logger::default(),
        empty_logger,
        filter_only_logger,
    ] {
        assert!(logger.level_mask().is_empty());
        logger.log(&record);
    }

    assert!(errors.errors().is_empty());
}

#[test]
fn deriving_from_noop_skips_field_iteration() {
    struct UnusedFields;

    impl IntoIterator for UnusedFields {
        type Item = (&'static str, bool);
        type IntoIter = std::iter::Empty<Self::Item>;

        fn into_iter(self) -> Self::IntoIter {
            panic!("a no-op logger must skip field iteration")
        }
    }

    let disabled = builder()
        .filter(LevelFilter::Off)
        .append(RecordingAppender::default())
        .build();
    for logger in [Logger::noop(), disabled] {
        let logger = logger
            .with_context(ThreadLocalContext::default())
            .with_fields(UnusedFields);
        assert!(logger.level_mask().is_empty());
    }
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

    logforth_core::info!(first, ["request" = "callsite"], "first request");
    logforth_core::info!(second, "second request");
    logforth_core::info!(parent, "parent");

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
    events[0].record.with(|record| {
        assert_eq!(
            record.key_values().get("request").and_then(|v| v.to_str()),
            Some("callsite")
        );
    });
}

#[test]
fn builder_method_order_is_commutative_while_preserving_chain_order() {
    let first = RecordingAppender::default();
    let second = RecordingAppender::default();

    // Register appenders BEFORE filters and context: filters and context must still apply
    // to both appenders in registration order.
    let logger = builder()
        .append(first.clone())
        .context(ContextFields::new([("first_ctx", "1")]))
        .fields(std::iter::empty::<(&str, &str)>())
        .filter(LevelFilter::MoreSevereEqual(Level::Info))
        .append(second.clone())
        .fields([("region", "us-east")])
        .context(ContextFields::new([("second_ctx", "2")]))
        .filter(LevelFilter::NotEqual(Level::Warn))
        .build();

    assert!(!logger.level_mask().contains(Level::Debug));
    assert!(logger.level_mask().contains(Level::Info));
    assert!(!logger.level_mask().contains(Level::Warn));

    logger.log(
        &RecordBuilder::new()
            .level(Level::Debug)
            .message(format_args!("dropped-debug"))
            .build(),
    );
    logger.log(
        &RecordBuilder::new()
            .level(Level::Warn)
            .message(format_args!("dropped-warn"))
            .build(),
    );
    logger.log(
        &RecordBuilder::new()
            .level(Level::Info)
            .message(format_args!("accepted-info"))
            .build(),
    );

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
struct CountingFilter {
    inner: LevelFilter,
    filter_calls: AtomicUsize,
}

impl CountingFilter {
    const fn new(inner: LevelFilter) -> Self {
        Self {
            inner,
            filter_calls: AtomicUsize::new(0),
        }
    }

    fn calls(&self) -> usize {
        self.filter_calls.load(Ordering::Acquire)
    }
}

impl Filter for CountingFilter {
    fn level_hint(&self, level: Level) -> LevelHint {
        self.inner.level_hint(level)
    }

    fn filter(&self, record: &Record, ctx: &dyn Context) -> FilterResult {
        self.filter_calls.fetch_add(1, Ordering::Release);
        self.inner.filter(record, ctx)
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
            .key_values()
            .get("sampled")
            .and_then(|v| v.to_bool())
            .unwrap_or(false);
        let mut ctx_sampled = false;
        let _ = ctx.visit(&mut |k: KeyView, v: ValueView| {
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
    logforth_core::debug!(logger, "unsampled");
    logforth_core::debug!(sampled, "sampled");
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
            .fields(std::iter::empty::<(&str, &str)>())
            .fields([("destination", "alerts")]),
        )
        .append(
            Filtered::new(WithContext::new(outside.clone()).context(sampled))
                .filter(SampledDebugPromoter)
                .filter(LevelFilter::Off),
        )
        .append(sibling.clone())
        .build();

    logforth_core::debug!(logger, "scoped");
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
fn level_bitmask_prunes_disabled_calls_while_promotion_filters_override_downstream_thresholds() {
    let counting = Arc::new(CountingFilter::new(LevelFilter::NotEqual(Level::Warn)));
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

    // Branch 1 accepts Info..=Fatal4 except Warn; Branch 2 accepts Debug | Error..=Fatal4.
    assert!(!logger.level_mask().contains(Level::Trace));
    assert!(logger.level_mask().contains(Level::Debug));
    assert!(!logger.level_mask().contains(Level::Debug2));
    assert!(logger.level_mask().contains(Level::Info));
    assert!(!logger.level_mask().contains(Level::Warn));
    assert!(logger.level_mask().contains(Level::Error));

    // Statically disabled levels (Trace, Warn) and Branch-1-disabled levels (Debug) must never
    // invoke `CountingFilter::filter` on Branch 1.
    for (level, msg) in [
        (Level::Trace, "pruned-trace"),
        (Level::Warn, "pruned-warn"),
        (Level::Debug, "unsampled-debug"),
    ] {
        logger.log(
            &RecordBuilder::new()
                .level(level)
                .message(format_args!("{msg}"))
                .build(),
        );
    }
    assert_eq!(counting.calls(), 0);
    assert!(narrowed_sink.messages().is_empty());
    assert!(promoted_sink.messages().is_empty());

    // Promoted Debug short-circuits Branch 2's `Error` filter via `FilterResult::Accept`.
    let sampled_kv = [(Key::new("sampled"), Value::bool(true))];
    logger.log(
        &RecordBuilder::new()
            .level(Level::Debug)
            .key_values(sampled_kv.as_slice())
            .message(format_args!("sampled-debug"))
            .build(),
    );
    assert_eq!(counting.calls(), 0);
    assert_eq!(promoted_sink.messages(), ["sampled-debug"]);

    let debug = RecordBuilder::new()
        .level(Level::Debug)
        .message(format_args!("scoped-debug"))
        .build();
    {
        let _scope = ThreadLocalContext::scope([("sampled", true)]);
        logger.log(&debug);
    }
    assert_eq!(promoted_sink.messages(), ["sampled-debug", "scoped-debug"]);
    logger.log(&debug);

    // Info runs Branch 1's filter chain; Error runs both branches.
    logger.log(
        &RecordBuilder::new()
            .level(Level::Info)
            .message(format_args!("info-msg"))
            .build(),
    );
    logger.log(
        &RecordBuilder::new()
            .level(Level::Error)
            .message(format_args!("error-msg"))
            .build(),
    );

    assert_eq!(counting.calls(), 2);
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

    let record = RecordBuilder::new()
        .message(format_args!("event-1"))
        .build();
    logger.log(&record);

    assert_eq!(healthy_sibling.messages(), ["event-1"]);
    assert_eq!(healthy_trailing.messages(), ["event-1"]);

    assert!(replaced_errors.errors().is_empty());
    let reports = errors.errors();
    assert_eq!(reports.len(), 2);
    assert!(reports[0].contains("primary disk full"));
    assert!(reports[1].contains("network error"));

    let silent_logger = builder()
        .error_sink(BlackHoleErrorSink::new())
        .append(FailingAppender::new("silenced failure"))
        .build();
    silent_logger.log(&record);
}

#[derive(Debug)]
struct SubstringRejectFilter(&'static str);

impl Filter for SubstringRejectFilter {
    fn level_hint(&self, _: Level) -> LevelHint {
        LevelHint::MayDefer
    }

    fn filter(&self, record: &Record, _: &dyn Context) -> FilterResult {
        if record
            .message()
            .is_some_and(|message| message.to_string().contains(self.0))
        {
            FilterResult::Reject
        } else {
            FilterResult::Neutral
        }
    }
}

#[derive(Debug)]
struct PrefixLayout(&'static str);

impl Layout for PrefixLayout {
    fn format(&self, record: &Record, ctx: &dyn Context, buf: &mut Vec<u8>) -> Result<(), Error> {
        write!(
            buf,
            "{}:{}",
            self.0,
            record.message().unwrap_or(format_args!(""))
        )
        .unwrap();
        ctx.visit(&mut |k: KeyView, v: ValueView| {
            write!(buf, " {k}={v}").unwrap();
            Ok(())
        })
    }
}

#[test]
fn pointer_forwarding_covers_box_arc_and_static_across_all_five_traits() {
    static STATIC_FILTER: SubstringRejectFilter = SubstringRejectFilter("drop-static");
    static STATIC_LAYOUT: PrefixLayout = PrefixLayout("static");
    static STATIC_CONTEXT: LazyLock<ContextFields> =
        LazyLock::new(|| ContextFields::new([("origin", "static")]));
    static STATIC_APPEND: LazyLock<RecordingAppender> =
        LazyLock::new(|| RecordingAppender::with_layout(&STATIC_LAYOUT));
    static STATIC_ERROR_SINK: LazyLock<RecordingErrorSink> =
        LazyLock::new(RecordingErrorSink::default);

    let arc_filter: Arc<dyn Filter> = Arc::new(SubstringRejectFilter("drop-arc"));
    let arc_layout: Arc<dyn Layout> = Arc::new(PrefixLayout("arc"));
    let arc_ctx = Arc::new(ContextFields::new([("tenant", "acme")]));
    let arc_append = Arc::new(RecordingAppender::with_layout(arc_layout));
    let errors = RecordingErrorSink::default();
    let arc_error_sink: Arc<dyn ErrorSink> = Arc::new(errors.clone());
    let box_layout: Box<dyn Layout> = Box::new(PrefixLayout("box"));
    let boxed_records = RecordingAppender::with_layout(box_layout);
    let box_append: Box<dyn Append> = Box::new(boxed_records.clone());
    let box_filter: Box<dyn Filter> = Box::new(SubstringRejectFilter("drop-box"));
    let box_ctx: Box<dyn Context> = Box::new(ContextFields::new([("origin", "box")]));
    let box_error_sink: Box<dyn ErrorSink> = Box::new(arc_error_sink);
    let box_logger = builder()
        .error_sink(box_error_sink)
        .filter(box_filter)
        .context(box_ctx)
        .append(box_append)
        .append(FailingAppender::new("sink error"))
        .build();
    for msg in ["keep", "drop-box"] {
        box_logger.log(&RecordBuilder::new().message(format_args!("{msg}")).build());
    }
    assert_eq!(boxed_records.lines(), ["box:keep origin=box"]);
    assert_eq!(errors.errors().len(), 1);
    assert!(errors.errors()[0].contains("sink error"));

    let dyn_ctx: Arc<dyn Context> = arc_ctx.clone();
    let dyn_append: Arc<dyn Append> = arc_append.clone();
    let logger = builder()
        .error_sink(&*STATIC_ERROR_SINK)
        .append(
            WithContext::new(Filtered::new(arc_append.clone()).filter(arc_filter.clone()))
                .context(arc_ctx),
        )
        .append(WithContext::new(Filtered::new(dyn_append).filter(arc_filter)).context(dyn_ctx))
        .append(
            WithContext::new(Filtered::new(&*STATIC_APPEND).filter(&STATIC_FILTER))
                .context(&*STATIC_CONTEXT),
        )
        .append(Filtered::new(FailingAppender::new("static sink error")).filter(&STATIC_FILTER))
        .build();

    for msg in ["keep", "drop-arc", "drop-static"] {
        logger.log(&RecordBuilder::new().message(format_args!("{msg}")).build());
    }

    assert_eq!(
        arc_append.lines(),
        [
            "arc:keep tenant=acme",
            "arc:keep tenant=acme",
            "arc:drop-static tenant=acme",
            "arc:drop-static tenant=acme",
        ]
    );

    assert_eq!(
        STATIC_APPEND.lines(),
        ["static:keep origin=static", "static:drop-arc origin=static"]
    );
    let static_errors = STATIC_ERROR_SINK.errors();
    assert_eq!(static_errors.len(), 2);
    assert!(
        static_errors
            .iter()
            .all(|m| m.contains("static sink error"))
    );
}

#[test]
fn hot_path_handles_preserve_compact_memory_layout() {
    assert_eq!(size_of::<Logger>(), size_of::<usize>());
    assert_eq!(size_of::<Error>(), size_of::<usize>());
    assert_eq!(size_of::<Result<(), Error>>(), size_of::<usize>());
    assert_eq!(size_of::<Option<Level>>(), size_of::<u8>());
}
