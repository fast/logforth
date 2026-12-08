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

//! How to share a tuned OpenTelemetry SdkLoggerProvider across process-global channels with
//! explicit shutdown?
//!
//! The general and metering channels share one batch queue and service resource. Versioned
//! instrumentation scopes identify their records. A short-lived backfill logger uses the same
//! provider and can drop while both channels continue logging.
//!
//! Rust leaves process-global statics alive at exit. Keep a provider handle in a local shutdown
//! guard so returning from `main` flushes the queue and shuts down the exporter.

use std::sync::OnceLock;
use std::time::Duration;

use logforth::Logger;
use logforth::append::opentelemetry::OpentelemetryLog;
use logforth::append::opentelemetry::opentelemetry::InstrumentationScope;
use logforth::append::opentelemetry::opentelemetry::KeyValue;
use logforth::append::opentelemetry::opentelemetry_sdk::Resource;
use logforth::append::opentelemetry::opentelemetry_sdk::error::OTelSdkResult;
use logforth::append::opentelemetry::opentelemetry_sdk::logs::BatchConfigBuilder;
use logforth::append::opentelemetry::opentelemetry_sdk::logs::BatchLogProcessor;
use logforth::append::opentelemetry::opentelemetry_sdk::logs::LogBatch;
use logforth::append::opentelemetry::opentelemetry_sdk::logs::LogExporter;
use logforth::append::opentelemetry::opentelemetry_sdk::logs::SdkLoggerProvider;

static LOGGERS: OnceLock<Loggers> = OnceLock::new();

#[derive(Debug)]
struct Loggers {
    general: Logger,
    metering: Logger,
}

#[derive(Debug)]
struct ConsoleLogExporter;

impl LogExporter for ConsoleLogExporter {
    async fn export(&self, batch: LogBatch<'_>) -> OTelSdkResult {
        println!("Exporting batch:");
        for (record, scope) in batch.iter() {
            println!(
                "  scope={} version={} body={:?}",
                scope.name(),
                scope.version().unwrap_or("(unspecified)"),
                record.body()
            );
        }
        Ok(())
    }

    fn shutdown_with_timeout(&self, _timeout: Duration) -> OTelSdkResult {
        println!("Exporter shut down");
        Ok(())
    }
}

struct ProviderShutdownGuard(SdkLoggerProvider);

impl Drop for ProviderShutdownGuard {
    fn drop(&mut self) {
        if let Err(err) = self.0.shutdown() {
            eprintln!("Failed to shut down telemetry: {err}");
        }
    }
}

fn init_telemetry() -> ProviderShutdownGuard {
    let config = BatchConfigBuilder::default()
        .with_max_queue_size(4096)
        .with_scheduled_delay(Duration::from_secs(2))
        .build();
    let processor = BatchLogProcessor::builder(ConsoleLogExporter)
        .with_batch_config(config)
        .build();
    let resource = Resource::builder()
        .with_service_name("storefront")
        .with_attributes([
            KeyValue::new("service.version", "1.4"),
            KeyValue::new("deployment.environment.name", "production"),
        ])
        .build();
    let provider = SdkLoggerProvider::builder()
        .with_log_processor(processor)
        .with_resource(resource)
        .build();

    let channel = |name, version| {
        let scope = InstrumentationScope::builder(name)
            .with_version(version)
            .build();
        logforth::builder()
            .dispatch(|d| d.append(OpentelemetryLog::new(scope, provider.clone())))
            .build()
    };
    LOGGERS
        .set(Loggers {
            general: channel("storefront", "1.4"),
            metering: channel("metering", "2.0"),
        })
        .expect("telemetry already initialized");
    ProviderShutdownGuard(provider)
}

fn main() {
    let shutdown = init_telemetry();
    let provider = &shutdown.0;
    {
        let scope = InstrumentationScope::builder("backfill_job").build();
        let job = logforth::builder()
            .dispatch(|d| d.append(OpentelemetryLog::new(scope, provider.clone())))
            .build();
        logforth::info!(job, "backfill complete");
    }
    println!("Backfill logger dropped");
    let channels = LOGGERS.get().expect("telemetry initialized");
    logforth::info!(channels.general, "serving requests");
    logforth::info!(channels.metering, "recording usage");
    println!("Exiting main, shutting down the shared provider");
}
