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

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::OnceLock;

use fastrace::Span;
use fastrace::collector::Config;
use fastrace::collector::Reporter;
use fastrace::collector::SpanContext;
use fastrace::collector::SpanId;
use fastrace::collector::SpanRecord;
use fastrace::collector::TraceId;
use fastrace::local::LocalSpan;
use logforth::LoggerBuilder;
use logforth::append::Append;
use logforth::append::fastrace::FastraceEvent;
use logforth::diagnostic::ThreadLocalDiagnostic;
use logforth::record::RecordBuilder;
use tests_integration::FailingDiagnostic;

#[derive(Clone, Default)]
struct MemoryReporter {
    spans: Arc<Mutex<Vec<SpanRecord>>>,
}

impl Reporter for MemoryReporter {
    fn report(&mut self, spans: Vec<SpanRecord>) {
        self.spans.lock().unwrap().extend(spans);
    }
}

fn global_spans() -> &'static Arc<Mutex<Vec<SpanRecord>>> {
    static REPORTER: OnceLock<Arc<Mutex<Vec<SpanRecord>>>> = OnceLock::new();
    REPORTER.get_or_init(|| {
        let spans = Arc::new(Mutex::new(Vec::new()));
        fastrace::set_reporter(
            MemoryReporter {
                spans: spans.clone(),
            },
            Config::default(),
        );
        spans
    })
}

fn spans_for_trace(trace_id: TraceId) -> Vec<SpanRecord> {
    global_spans()
        .lock()
        .unwrap()
        .iter()
        .filter(|span| span.trace_id == trace_id)
        .cloned()
        .collect()
}

#[test]
fn fastrace_event_records_payloads_structured_fields_and_nested_spans_on_flush() {
    let _ = global_spans();
    let trace_id = TraceId(0x1001);

    let logger = LoggerBuilder::new()
        .diagnostic(ThreadLocalDiagnostic::new())
        .append(FastraceEvent::new())
        .build();

    {
        let root = Span::root("root-op", SpanContext::new(trace_id, SpanId(0)));
        let _root_guard = root.set_local_parent();
        let _diag_guard = ThreadLocalDiagnostic::scope([("tenant", "acme")]);

        logforth::info!(
            logger,
            ["attempt" = 1u64, "cached" = true],
            "static message"
        );

        {
            let _child = LocalSpan::enter_with_local_parent("child-op");
            logforth::warn!(logger, ["code" = 429u64], "retry attempt {}", 2);
        }
    }

    fastrace::flush();

    let spans = spans_for_trace(trace_id);
    assert_eq!(spans.len(), 2);

    let root_span = spans.iter().find(|s| s.name == "root-op").unwrap();
    assert_eq!(root_span.events.len(), 1);
    let first = &root_span.events[0];
    assert_eq!(first.name, "static message");
    assert!(first.timestamp_unix_ns > 0);
    assert_eq!(
        first.properties,
        vec![
            (Cow::Borrowed("level"), Cow::Borrowed("INFO")),
            (Cow::Borrowed("attempt"), Cow::Borrowed("1")),
            (Cow::Borrowed("cached"), Cow::Borrowed("true")),
            (Cow::Borrowed("tenant"), Cow::Borrowed("acme")),
        ]
    );

    let child_span = spans.iter().find(|s| s.name == "child-op").unwrap();
    assert_eq!(child_span.events.len(), 1);
    let second = &child_span.events[0];
    assert_eq!(second.name, "retry attempt 2");
    assert!(second.timestamp_unix_ns > 0);
    assert_eq!(
        second.properties,
        vec![
            (Cow::Borrowed("level"), Cow::Borrowed("WARN")),
            (Cow::Borrowed("code"), Cow::Borrowed("429")),
            (Cow::Borrowed("tenant"), Cow::Borrowed("acme")),
        ]
    );
}

#[test]
fn fastrace_event_consumes_non_empty_string_event_names() {
    let _ = global_spans();
    let trace_id = TraceId(0x1004);
    let logger = LoggerBuilder::new().append(FastraceEvent::new()).build();

    {
        let root = Span::root("orders", SpanContext::new(trace_id, SpanId(0)));
        let _guard = root.set_local_parent();
        logforth::info!(
            logger,
            ["event_name" = "order.created", "id" = 42u64],
            "created order"
        );
        logforth::info!(logger, ["event_name" = "order.closed", "id" = 42u64]);
        let dyn_name = String::from("order.dynamic");
        logforth::info!(logger, ["event_name" = dyn_name]);
        logforth::info!(logger, ["event_name" = ""], "fallback");
    }
    fastrace::flush();

    let spans = spans_for_trace(trace_id);
    let events = &spans[0].events;
    assert_eq!(events.len(), 4);
    let assert_event = |index: usize, name: &str, properties: &[(&str, &str)]| {
        let event = &events[index];
        assert_eq!(event.name, name);
        let actual: Vec<_> = event
            .properties
            .iter()
            .map(|(k, v)| (k.as_ref(), v.as_ref()))
            .collect();
        assert_eq!(actual, properties, "{name}");
    };
    assert_event(
        0,
        "order.created",
        &[
            ("level", "INFO"),
            ("message", "created order"),
            ("id", "42"),
        ],
    );
    assert_event(1, "order.closed", &[("level", "INFO"), ("id", "42")]);
    assert_event(2, "order.dynamic", &[("level", "INFO")]);
    assert_event(3, "fallback", &[("level", "INFO"), ("event_name", "")]);
}

#[test]
fn fastrace_event_skips_untraced_and_unsampled_logs_and_propagates_sampled_visitor_errors() {
    let _ = global_spans();
    let appender = FastraceEvent::new();
    let probe = FailingDiagnostic::new("diagnostic failure");
    let record = RecordBuilder::new().payload(format_args!("event")).build();
    appender.append(&record, &probe).unwrap();

    let unsampled_trace = TraceId(0x1002);
    {
        let unsampled = Span::root(
            "unsampled-op",
            SpanContext::new(unsampled_trace, SpanId(0)).sampled(false),
        );
        let _guard = unsampled.set_local_parent();
        appender.append(&record, &probe).unwrap();
    }
    fastrace::flush();
    assert!(spans_for_trace(unsampled_trace).is_empty());

    let sampled_trace = TraceId(0x1003);
    {
        let sampled = Span::root("sampled-op", SpanContext::new(sampled_trace, SpanId(0)));
        let _guard = sampled.set_local_parent();
        let err = appender.append(&record, &probe).unwrap_err();
        assert_eq!(err.message(), "diagnostic failure");
        appender.append(&record, &()).unwrap();
    }
    fastrace::flush();

    let spans = spans_for_trace(sampled_trace);
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].events.len(), 1);
    assert_eq!(spans[0].events[0].name, "event");
}
