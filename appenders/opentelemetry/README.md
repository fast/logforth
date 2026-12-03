# Logforth OpenTelemetry Appender

`logforth-append-opentelemetry` provides [`OpentelemetryLog`](https://docs.rs/logforth-append-opentelemetry/0.5.0/logforth_append_opentelemetry/struct.OpentelemetryLog.html), a `logforth_core::Append` implementation that exports structured [`opentelemetry`](https://crates.io/crates/opentelemetry) log records through an `opentelemetry_sdk::logs::SdkLoggerProvider`.

Most applications can enable this crate through the [`logforth`](https://crates.io/crates/logforth) facade crate with the `append-opentelemetry` feature (exposed as `logforth::append::OpentelemetryLog` and `logforth::append::opentelemetry`). Depend on `logforth-append-opentelemetry` directly when composing split `logforth-*` crates onto `logforth-core`.

## Quick start

Neither `logforth` nor `logforth-append-opentelemetry` bundles a concrete transport exporter. Add an exporter crate such as [`opentelemetry-otlp`](https://crates.io/crates/opentelemetry-otlp) with your chosen protocol features alongside Logforth:

```shell
cargo add logforth-core logforth-append-opentelemetry
cargo add opentelemetry-otlp --no-default-features --features logs,http-proto,reqwest-blocking-client
```

```rust
use logforth_append_opentelemetry::OpentelemetryLog;
use logforth_append_opentelemetry::opentelemetry::InstrumentationScope;
use logforth_append_opentelemetry::opentelemetry_sdk::Resource;
use logforth_append_opentelemetry::opentelemetry_sdk::logs::SdkLoggerProvider;
use logforth_core::LoggerBuilder;
use logforth_core::record::Level;
use logforth_core::record::LevelFilter;
use opentelemetry_otlp::LogExporter;
use opentelemetry_otlp::WithExportConfig;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let exporter = LogExporter::builder()
        .with_http()
        .with_endpoint("http://localhost:4318/v1/logs")
        .build()?;

    let provider = SdkLoggerProvider::builder()
        .with_batch_exporter(exporter)
        .with_resource(Resource::builder().with_service_name("my_service").build())
        .build();
    let scope = InstrumentationScope::builder("my_service").build();

    let logger = LoggerBuilder::new()
        .dispatch(|d| {
            d.filter(LevelFilter::MoreSevereEqual(Level::Info))
                .append(OpentelemetryLog::new(scope, provider.clone()))
        })
        .build();

    logforth_core::info!(logger, ["port" = 8080], "server listening");
    provider.shutdown()?;
    Ok(())
}
```

## Record mapping and API

Each `Record` is projected onto an `opentelemetry_sdk::logs::SdkLogRecord`:

| `SdkLogRecord` field       | Source in Logforth                                                                                                                                                  |
| :------------------------- | :------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `timestamp`                | `Record::time()` (event creation time, preserved across `Async` queues and explicit `RecordBuilder::time`).                                                         |
| `observed_timestamp`       | `SystemTime::now()` captured when `OpentelemetryLog::append` processes the record.                                                                                  |
| `severity_number` / `text` | 1-to-1 mapping across all 24 `Level` variants (`Trace`..=`Fatal4` -> `Severity::Trace`..=`Severity::Fatal4`) and `Level::name()`.                                   |
| `body`                     | `AnyValue::String` from `Record::payload()` (omitted when empty), or custom `AnyValue` via `MakeBody` (such as `MakeBodyLayout`).                                   |
| `trace_context`            | Extracted from `Diagnostic` `("trace_id", "span_id")` (32- and 16-digit non-zero hex) and optional boolean `"sampled"`.                                             |
| `attributes`               | Present `code.module.name` (`module_path`), `code.file.path`, `code.line.number`, `code.column.number`, remaining `Diagnostic` entries, and `Record::key_values()`. |

| `OpentelemetryLog` method   | Effect                                                                                                   |
| :-------------------------- | :------------------------------------------------------------------------------------------------------- |
| `new(scope, provider)`      | Emits records through `provider` (`SdkLoggerProvider`) under `scope` (`InstrumentationScope`).           |
| `with_make_body(make_body)` | Overrides how `SdkLogRecord` bodies (`AnyValue`) are constructed via a custom `MakeBody` implementation. |
| `allow_duplicate_keys()`    | Forwards attributes in source location, diagnostic, then record order without deduplicating keys.        |

By default, `OpentelemetryLog` enforces unique top-level attribute keys per the [OpenTelemetry attribute collection specification](https://opentelemetry.io/docs/specs/otel/common/#attribute-collections): explicit `Record::key_values()` override colliding `Diagnostic` entries, `Diagnostic` entries override `code.*` source location attributes, and the last entry wins within each source while preserving relative order. Because many receivers handle duplicate attribute keys unpredictably, callers enabling `allow_duplicate_keys()` are responsible for ensuring exported keys are unique unless targeting a custom processor designed for repeated keys.

`opentelemetry` and `opentelemetry_sdk` are re-exported at `logforth_append_opentelemetry::{opentelemetry, opentelemetry_sdk}` so callers do not need direct Cargo dependencies solely to name SDK traits or types.

## Usage notes

- **Sharing a provider and custom processors**: Configure `Resource`, `SimpleLogProcessor`, or `BatchLogProcessor` (`BatchConfigBuilder`) on `SdkLoggerProvider::builder()`, then clone `provider` into each `OpentelemetryLog::new(scope, provider.clone())` channel.
- **Provider lifecycle and `static` loggers**: Retain a `provider` clone to call `provider.force_flush()` on demand or `provider.shutdown()` before process exit (`Append::flush` also delegates to `SdkLoggerProvider::force_flush`). While `SdkLoggerProvider` shuts down automatically when its last reference drops, `static` loggers never drop at exit and therefore require an explicit `provider.shutdown()`.
- **Trace-log correlation**: Pair `OpentelemetryLog` with [`logforth-diagnostic-fastrace`](https://crates.io/crates/logforth-diagnostic-fastrace) (`FastraceDiagnostic`) or any `Diagnostic` emitting `"trace_id"` (32-digit non-zero hex) and `"span_id"` (16-digit non-zero hex), plus optional boolean `"sampled"`, to populate `LogRecord::set_trace_context`.
- **Filter exporter transport targets at `DEBUG` / `TRACE`**: When bridging global `log` output at `DEBUG` or `TRACE`, raise thresholds for your exporter's transport crates (such as `reqwest`, `h2`, `hyper`, `tonic`, and `tower`) to `WARN` to avoid log amplification outside the SDK batch worker thread.
- **Custom body construction (`MakeBody` vs. `MakeBodyLayout`)**: `MakeBody` can construct any `AnyValue` (`String`, `Map`, `ListAny`, `Bytes`, or scalar). Because `Layout::format` outputs `Vec<u8>`, `MakeBodyLayout` emits `AnyValue::Bytes` (OTLP `bytes_value`, rendered as Base64 in backends like Grafana Loki); implement `MakeBody` directly to emit UTF-8 `AnyValue::String` or structured `AnyValue` bodies.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-append-opentelemetry/0.5.0/logforth_append_opentelemetry/)
- [Logforth facade crate](https://docs.rs/logforth/0.31.0/logforth/)

## License

Licensed under the Apache License, Version 2.0.
