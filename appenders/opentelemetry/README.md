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

    let logger = LoggerBuilder::new()
        .dispatch(|d| {
            d.filter(LevelFilter::MoreSevereEqual(Level::Info))
                .append(OpentelemetryLog::new("my_service", provider))
        })
        .build();

    logforth_core::info!(logger, ["port" = 8080], "server listening");
    logger.flush();
    Ok(())
}
```

## Record mapping and constructors

Each `Record` is projected onto an `opentelemetry_sdk::logs::SdkLogRecord`:

| `SdkLogRecord` field       | Source in Logforth                                                                                                                  |
| :------------------------- | :---------------------------------------------------------------------------------------------------------------------------------- |
| `timestamp`                | `Record::time()` (event creation time, preserved across `Async` queues and explicit `RecordBuilder::time`).                         |
| `observed_timestamp`       | `SystemTime::now()` captured when `OpentelemetryLog::append` processes the record.                                                  |
| `severity_number` / `text` | 1-to-1 mapping across all 24 `Level` variants (`Trace`..=`Fatal4` -> `Severity::Trace`..=`Severity::Fatal4`) and `Level::name()`.   |
| `body`                     | `AnyValue::String` from `Record::payload()` (omitted when empty), or custom `AnyValue` via `MakeBody` (such as `MakeBodyLayout`).   |
| `trace_context`            | Extracted from `Diagnostic` `("trace_id", "span_id")` (32- and 16-digit non-zero hex) and optional boolean `"sampled"`.             |
| `attributes`               | Present `module_path`, `file`, `line`, `column`, followed by typed `Record::key_values()` and unshadowed `Diagnostic` entries.      |

| `OpentelemetryLog` method         | Effect                                                                                                                     |
| :-------------------------------- | :------------------------------------------------------------------------------------------------------------------------- |
| `new(name, provider)`             | Emits records through `provider` (`SdkLoggerProvider`) under an `InstrumentationScope` named `name`.                       |
| `new_with_scope(scope, provider)` | Emits records through `provider` under a custom `InstrumentationScope` (`version`, `schema_url`, and scope `attributes`).  |
| `with_make_body(make_body)`       | Overrides how `SdkLogRecord` bodies (`AnyValue`) are constructed via a custom `MakeBody` implementation.                   |

`opentelemetry` and `opentelemetry_sdk` are re-exported at `logforth_append_opentelemetry::{opentelemetry, opentelemetry_sdk}` so callers do not need direct Cargo dependencies solely to name SDK traits or types.

### Sharing a provider and custom processors

Because `OpentelemetryLog` accepts an `SdkLoggerProvider` directly, one provider (configured with custom `Resource` attributes or a tuned `BatchLogProcessor`) can back multiple logging channels with distinct `InstrumentationScope` descriptors:

```rust
use logforth_append_opentelemetry::OpentelemetryLog;
use logforth_append_opentelemetry::opentelemetry::InstrumentationScope;
use logforth_append_opentelemetry::opentelemetry_sdk::logs::SdkLoggerProvider;

let provider = SdkLoggerProvider::builder().build();
let general = OpentelemetryLog::new("app", provider.clone());
let billing = OpentelemetryLog::new_with_scope(
    InstrumentationScope::builder("billing")
        .with_version("1.0.0")
        .build(),
    provider.clone(),
);
```

## Trace correlation and operational notes

- **Trace-log correlation**: Pair `OpentelemetryLog` with [`logforth-diagnostic-fastrace`](https://crates.io/crates/logforth-diagnostic-fastrace) (`FastraceDiagnostic`) or any `Diagnostic` emitting `"trace_id"` (32-digit non-zero hex) and `"span_id"` (16-digit non-zero hex), plus optional boolean `"sampled"`, to populate `LogRecord::set_trace_context`. Explicit `Record::key_values()` entries always remain ordinary `attributes`.
- **Filter exporter transport targets at `DEBUG` / `TRACE`**: OpenTelemetry's re-entrancy suppression (`Context::enter_telemetry_suppressed_scope`) is thread-local to the SDK batch worker thread, so any `LogExporter` that dispatches network I/O onto dedicated threads or spawned async tasks runs outside that guard. When bridging global `log` output at `DEBUG` or `TRACE`, raise the threshold for your exporter's transport crates to `WARN` (for example, `reqwest` for OTLP/HTTP, or `h2`, `hyper`, `tonic`, and `tower` when `tracing/log` is active) to prevent exporter log amplification.
- **Provider lifecycle and `static` loggers**: `Append::flush` calls `SdkLoggerProvider::force_flush`. `SdkLoggerProvider` is internally reference-counted: dropping one `OpentelemetryLog` never shuts down sibling appenders sharing the same provider, and `opentelemetry_sdk` automatically shuts down the provider when its final reference drops. Because Rust does not drop `static` items on process exit, retain a clone of `SdkLoggerProvider` and call `provider.shutdown()` explicitly before exiting when storing a `Logger` in a `static`.
- **Custom body construction (`MakeBody` vs. `MakeBodyLayout`)**: `MakeBody` is an open extension trait that can construct any `AnyValue` body (`String`, `Map`, `ListAny`, `Bytes`, or scalar) from `Record` and `Diagnostic`. Because `logforth_core::Layout::format` writes raw `Vec<u8>` bytes, the built-in `MakeBodyLayout` adapter emits `AnyValue::Bytes` (OTLP `bytes_value`, which backends such as Grafana Loki display as Base64); implement `MakeBody` directly when emitting UTF-8 `AnyValue::String` or structured `AnyValue` bodies.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-append-opentelemetry/0.5.0/logforth_append_opentelemetry/)
- [Logforth facade crate](https://docs.rs/logforth/0.31.0/logforth/)

## License

Licensed under the Apache License, Version 2.0.
