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

//! How to correlate logs with `fastrace` spans and record warnings as span events?
//!
//! Split stream logging and span event recording across two dispatches. Attach
//! `FastraceDiagnostic` to the stream dispatch so formatted logs carry `trace_id`, `span_id`, and
//! `sampled`, and attach `FastraceEvent` to a separate caller-thread dispatch so warnings are
//! recorded onto active sampled spans without duplicating trace IDs in event properties.

use fastrace::Span;
use fastrace::collector::Config;
use fastrace::collector::Reporter;
use fastrace::collector::SpanContext;
use fastrace::collector::SpanId;
use fastrace::collector::SpanRecord;
use fastrace::collector::TraceId;
use fastrace::local::LocalSpan;
use logforth::append::Stdout;
use logforth::append::fastrace::FastraceEvent;
use logforth::diagnostic::fastrace::FastraceDiagnostic;
use logforth::filter::LevelFilter;
use logforth::layout::json::JsonLayout;
use logforth::record::Level;

struct StdoutSpanReporter;

impl Reporter for StdoutSpanReporter {
    fn report(&mut self, spans: Vec<SpanRecord>) {
        for span in spans {
            println!(
                "span={} trace_id={:032x} span_id={:016x}",
                span.name, span.trace_id.0, span.span_id.0
            );
            for event in span.events {
                println!("  event={} properties={:?}", event.name, event.properties);
            }
        }
    }
}

fn main() {
    fastrace::set_reporter(StdoutSpanReporter, Config::default());
    let logger = logforth::builder()
        .dispatch(|d| {
            d.diagnostic(FastraceDiagnostic::new())
                .append(Stdout::new().with_layout(JsonLayout::new().utc()))
        })
        // Events use the caller's local span, which already identifies the trace and span.
        .dispatch(|d| {
            d.filter(LevelFilter::MoreSevereEqual(Level::Warn))
                .append(FastraceEvent::new())
        })
        .build();

    {
        let root = Span::root("handle_request", SpanContext::random());
        let _root = root.set_local_parent();
        logforth::info!(logger, "handling request");

        let _child = LocalSpan::enter_with_local_parent("load_profile");
        logforth::info!(logger, "loading profile");
        logforth::warn!(logger, ["profile_id" = 42u64], "profile cache miss");
    }
    {
        let unsampled = Span::root(
            "health_check",
            SpanContext::new(TraceId(1), SpanId::default()).sampled(false),
        );
        let _unsampled = unsampled.set_local_parent();
        logforth::warn!(logger, "health check delayed");
    }
    fastrace::flush();
}
