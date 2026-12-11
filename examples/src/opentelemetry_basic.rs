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

//! How to export structured logs and active trace context to OpenTelemetry?
//!
//! Build an `SdkLoggerProvider` with a batch exporter and a service resource. Pass the payment
//! scope and provider to `OpentelemetryLog::new`, then add `FastraceDiagnostic` to the logger
//! to attach the active span's trace context.
//! Retain a `provider` clone and call `provider.shutdown()` before exit to flush the batch and
//! shut down the exporter.

use fastrace::Span;
use fastrace::collector::SpanContext;
use logforth::append::opentelemetry::OpentelemetryLog;
use logforth::append::opentelemetry::opentelemetry::InstrumentationScope;
use logforth::append::opentelemetry::opentelemetry::Key;
use logforth::append::opentelemetry::opentelemetry_sdk::Resource;
use logforth::append::opentelemetry::opentelemetry_sdk::error::OTelSdkResult;
use logforth::append::opentelemetry::opentelemetry_sdk::logs::LogBatch;
use logforth::append::opentelemetry::opentelemetry_sdk::logs::LogExporter;
use logforth::append::opentelemetry::opentelemetry_sdk::logs::SdkLoggerProvider;
use logforth::diagnostic::fastrace::FastraceDiagnostic;

#[derive(Debug, Default)]
struct ConsoleLogExporter {
    service_name: String,
}

impl LogExporter for ConsoleLogExporter {
    fn set_resource(&mut self, resource: &Resource) {
        if let Some(name) = resource.get(&Key::new("service.name")) {
            self.service_name = name.to_string();
        }
    }

    async fn export(&self, batch: LogBatch<'_>) -> OTelSdkResult {
        for (record, scope) in batch.iter() {
            println!(
                "scope={} service.name={} severity={} body={:?}",
                scope.name(),
                self.service_name,
                record.severity_text().unwrap_or(""),
                record.body()
            );
            if let Some(name) = record.event_name() {
                println!("  event.name={name}");
            }
            if let Some(context) = record.trace_context() {
                println!(
                    "  trace_id={} span_id={}",
                    context.trace_id, context.span_id
                );
            }
            for (key, value) in record.attributes_iter() {
                println!("  {key}={value:?}");
            }
        }
        Ok(())
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Production applications can pass an opentelemetry_otlp::LogExporter here.
    let provider = SdkLoggerProvider::builder()
        .with_batch_exporter(ConsoleLogExporter::default())
        .with_resource(Resource::builder().with_service_name("checkout").build())
        .build();
    let logger = logforth::builder()
        .diagnostic(FastraceDiagnostic::new())
        .append(OpentelemetryLog::new(
            InstrumentationScope::builder("payment").build(),
            provider.clone(),
        ))
        .build();

    {
        let root = Span::root("authorize_payment", SpanContext::random());
        let _parent = root.set_local_parent();
        logforth::info!(
            logger,
            ["order_id" = 42u64, "currency" = "USD"],
            "payment authorized"
        );
    }
    logforth::info!(
        logger,
        metadata: ["event.name" = "payment.queued"],
        ["order_id" = 42u64],
        "payment queued for settlement"
    );
    logforth::info!(logger, ["queue_depth" = 7u64]);
    provider.shutdown()?;
    Ok(())
}
