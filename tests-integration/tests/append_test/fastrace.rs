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
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use fastrace::Span;
use fastrace::collector::Config;
use fastrace::collector::Reporter;
use fastrace::collector::SpanContext;
use fastrace::collector::SpanId;
use fastrace::collector::SpanRecord;
use fastrace::collector::TraceId;
use fastrace::local::LocalSpan;
use logforth_append_fastrace::FastraceEvent;
use logforth_core::Diagnostic;
use logforth_core::Error;
use logforth_core::LoggerBuilder;
use logforth_core::diagnostic::ThreadLocalDiagnostic;
use logforth_core::kv::Visitor;
use tests_integration::RecordingErrorSink;

const CONST_FASTRACE_EVENT: FastraceEvent = FastraceEvent::new();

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
        .dispatch(|d| {
            d.diagnostic(ThreadLocalDiagnostic::new())
                .append(CONST_FASTRACE_EVENT.clone())
        })
        .build();

    {
        let root = Span::root("root-op", SpanContext::new(trace_id, SpanId(0)));
        let _root_guard = root.set_local_parent();
        let _diag_guard = ThreadLocalDiagnostic::scope([("tenant", "acme")]);

        logforth_core::info!(
            logger,
            ["attempt" = 1u64, "cached" = true],
            "static message"
        );

        {
            let _child = LocalSpan::enter_with_local_parent("child-op");
            logforth_core::warn!(logger, ["code" = 429u64], "retry attempt {}", 2);
        }
    }

    logger.flush();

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
fn fastrace_event_skips_untraced_and_unsampled_logs_and_propagates_sampled_visitor_errors() {
    #[derive(Debug, Clone, Default)]
    struct ProbeDiagnostic {
        visits: Arc<AtomicUsize>,
        fail: Arc<AtomicBool>,
    }

    impl Diagnostic for ProbeDiagnostic {
        fn visit(&self, _visitor: &mut dyn Visitor) -> Result<(), Error> {
            self.visits.fetch_add(1, Ordering::SeqCst);
            if self.fail.load(Ordering::SeqCst) {
                return Err(Error::new("diagnostic failure"));
            }
            Ok(())
        }
    }

    let _ = global_spans();
    let probe = ProbeDiagnostic::default();
    probe.fail.store(true, Ordering::SeqCst);
    let error_sink = RecordingErrorSink::default();

    let logger = LoggerBuilder::new()
        .error_sink(error_sink.clone())
        .dispatch(|d| d.diagnostic(probe.clone()).append(FastraceEvent::default()))
        .build();

    // Outside any active span: `FastraceEvent` short-circuits without visiting diagnostics.
    logforth_core::info!(logger, "outside-span");
    assert_eq!(probe.visits.load(Ordering::SeqCst), 0);
    assert!(error_sink.errors().is_empty());

    // Inside an unsampled span (`sampled == false`): short-circuits without visiting diagnostics.
    let unsampled_trace = TraceId(0x1002);
    {
        let unsampled = Span::root(
            "unsampled-op",
            SpanContext::new(unsampled_trace, SpanId(0)).sampled(false),
        );
        let _guard = unsampled.set_local_parent();
        logforth_core::info!(logger, "inside-unsampled");
    }
    logger.flush();
    assert_eq!(probe.visits.load(Ordering::SeqCst), 0);
    assert!(error_sink.errors().is_empty());
    assert!(spans_for_trace(unsampled_trace).is_empty());

    // Inside a sampled span: diagnostic error propagates to `ErrorSink` without adding an event.
    let sampled_trace = TraceId(0x1003);
    {
        let sampled = Span::root("sampled-op", SpanContext::new(sampled_trace, SpanId(0)));
        let _guard = sampled.set_local_parent();
        logforth_core::error!(logger, "failing-event");
        probe.fail.store(false, Ordering::SeqCst);
        logforth_core::info!(logger, "recovered-event");
    }
    logger.flush();

    assert_eq!(probe.visits.load(Ordering::SeqCst), 2);
    assert_eq!(
        error_sink.errors(),
        vec!["failed to append record: diagnostic failure"]
    );

    let spans = spans_for_trace(sampled_trace);
    assert_eq!(spans.len(), 1);
    assert_eq!(spans[0].events.len(), 1);
    assert_eq!(spans[0].events[0].name, "recovered-event");
}
