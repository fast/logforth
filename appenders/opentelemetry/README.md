# Logforth OpenTelemetry Appender

`logforth-append-opentelemetry` provides [`OpenTelemetryLog`](https://docs.rs/logforth-append-opentelemetry/0.8.0/logforth_append_opentelemetry/struct.OpenTelemetryLog.html), an `Append` implementation that exports structured [`opentelemetry`](https://crates.io/crates/opentelemetry) log records through an `opentelemetry_sdk::logs::SdkLoggerProvider`.

Most applications can enable this crate through the [`logforth`](https://crates.io/crates/logforth) facade crate with the `append-opentelemetry` feature (exposed under `logforth::append::opentelemetry`). Depend on `logforth-append-opentelemetry` directly when composing split `logforth-*` crates onto `logforth-core`.

## Quick start

Neither `logforth` nor `logforth-append-opentelemetry` bundles a concrete transport exporter. Add an exporter crate such as [`opentelemetry-otlp`](https://crates.io/crates/opentelemetry-otlp) with your chosen protocol features alongside Logforth:

```shell
cargo add logforth-core logforth-append-opentelemetry
cargo add opentelemetry-otlp --no-default-features --features logs,http-proto,reqwest-blocking-client
```

```rust
use logforth_append_opentelemetry::OpenTelemetryLog;
use logforth_append_opentelemetry::opentelemetry::InstrumentationScope;
use logforth_append_opentelemetry::opentelemetry_sdk::Resource;
use logforth_append_opentelemetry::opentelemetry_sdk::logs::SdkLoggerProvider;
use logforth_core::LoggerBuilder;
use logforth_core::filter::LevelFilter;
use logforth_core::kv::Key;
use logforth_core::kv::Value;
use logforth_core::record::Level;
use logforth_core::record::Message;
use logforth_core::record::RecordBuilder;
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
        .filter(LevelFilter::MoreSevereEqual(Level::Info))
        .append(OpenTelemetryLog::new(scope, provider.clone()))
        .build();

    let attrs = [(Key::new("port"), Value::u64(8080))];
    let record = RecordBuilder::now()
        .level(Level::Info)
        .attributes(&attrs)
        .message(Message::new("server listening"))
        .build();
    logger.log(&record);
    provider.shutdown()?;
    Ok(())
}
```

## Record mapping and API

Each `Record` is projected onto an `opentelemetry_sdk::logs::SdkLogRecord`:

| `SdkLogRecord` field       | Source in Logforth                                                                                                                                                  |
| :------------------------- | :------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `timestamp`                | `Record::time()` (event creation time, preserved across `Async` queues and explicit `RecordBuilder::time`).                                                         |
| `observed_timestamp`       | `SystemTime::now()` captured when `OpenTelemetryLog::append` processes the record.                                                                                  |
| `severity_number` / `text` | 1-to-1 mapping across all 24 `Level` variants (`Trace`..=`Fatal4` -> `Severity::Trace`..=`Severity::Fatal4`) and `Level::name()`.                                   |
| `body`                     | `AnyValue::String` from `Record::message()` (omitted when unset), or custom `AnyValue` via `MakeBody` (such as `MakeBodyLayout`).                                   |
| `trace_context`            | Extracted from `Context` `("trace_id", "span_id")` (32- and 16-digit non-zero hex) and optional 2-digit hex `"trace_flags"`.                                     |
| `attributes`               | Present `code.module.name` (`module_path`), `code.file.path`, `code.line.number`, `code.column.number`, remaining `Context` entries, and `Record::attributes()`. |

| `OpenTelemetryLog` method   | Effect                                                                                                   |
| :-------------------------- | :------------------------------------------------------------------------------------------------------- |
| `new(scope, provider)`      | Emits records through `provider` (`SdkLoggerProvider`) under `scope` (`InstrumentationScope`).           |
| `with_make_body(make_body)` | Overrides how `SdkLogRecord` bodies (`AnyValue`) are constructed via a custom `MakeBody` implementation. |
| `allow_duplicate_keys()`    | Forwards attributes in source location, context, then record order without deduplicating keys.           |

By default, `OpenTelemetryLog` enforces unique top-level attribute keys per the [OpenTelemetry attribute collection specification](https://opentelemetry.io/docs/specs/otel/common/#attribute-collections): explicit `Record::attributes()` override colliding `Context` entries, `Context` entries override `code.*` source location attributes, and the last entry wins within each source while preserving relative order. Enable `allow_duplicate_keys()` only when your processor or backend accepts repeated keys.

`opentelemetry` and `opentelemetry_sdk` are re-exported at `logforth_append_opentelemetry::{opentelemetry, opentelemetry_sdk}` so callers do not need direct Cargo dependencies solely to name SDK traits or types.

## Usage notes

- **Sharing a provider and custom processors**: Configure `Resource`, `SimpleLogProcessor`, or `BatchLogProcessor` (`BatchConfigBuilder`) on `SdkLoggerProvider::builder()`, then clone `provider` into each `OpenTelemetryLog::new(scope, provider.clone())` channel.
- **Provider lifecycle and `static` loggers**: Retain a `provider` clone to call `provider.force_flush()` on demand or `provider.shutdown()` before process exit. While `SdkLoggerProvider` shuts down automatically when its last reference drops, `static` loggers never drop at exit and therefore require an explicit `provider.shutdown()`.
- **Trace-log correlation**: Pair `OpenTelemetryLog` with [`logforth-context-fastrace`](https://crates.io/crates/logforth-context-fastrace) (`FastraceContext`) or any `Context` emitting `"trace_id"` (32-digit non-zero hex) and `"span_id"` (16-digit non-zero hex), plus optional 2-digit hex `"trace_flags"`, to populate `LogRecord::set_trace_context`.
- **Filter exporter transport targets at `DEBUG` / `TRACE`**: When bridging global `log` output at `DEBUG` or `TRACE`, raise thresholds for the exporter's transport crates (`reqwest`, `hyper`, `h2`, `tonic`, and `tower`) to `WARN` so exporting logs does not produce more logs.
- **Custom body construction**: `MakeBody` can construct any `AnyValue`, such as `String`, `Map`, `ListAny`, or `Bytes`, or return `Ok(None)` to omit the body per record. `MakeBodyLayout` emits `AnyValue::Bytes`, which backends like Grafana Loki often render as Base64; implement `MakeBody` directly to emit UTF-8 `AnyValue::String` or structured `AnyValue` bodies.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-append-opentelemetry/0.8.0/logforth_append_opentelemetry/)
- [Logforth facade crate](https://docs.rs/logforth/0.34.0/logforth/)

## License

Licensed under the Apache License, Version 2.0.
