# Logforth OpenTelemetry Appender

`logforth-append-opentelemetry` provides [`OpentelemetryLog`](https://docs.rs/logforth-append-opentelemetry/0.5.0/logforth_append_opentelemetry/struct.OpentelemetryLog.html) and [`OpentelemetryLogBuilder`](https://docs.rs/logforth-append-opentelemetry/0.5.0/logforth_append_opentelemetry/struct.OpentelemetryLogBuilder.html), a `logforth_core::Append` implementation that batches and exports structured [`opentelemetry`](https://crates.io/crates/opentelemetry) log records through any `opentelemetry_sdk::logs::LogExporter`.

Most applications can enable this crate through the [`logforth`](https://crates.io/crates/logforth) facade crate with the `append-opentelemetry` feature (exposed as `logforth::append::OpentelemetryLog` and `logforth::append::opentelemetry`). Depend on `logforth-append-opentelemetry` directly when composing split `logforth-*` crates onto `logforth-core`.

## Quick start

Neither `logforth` nor `logforth-append-opentelemetry` bundles a concrete transport exporter. Add an exporter crate such as [`opentelemetry-otlp`](https://crates.io/crates/opentelemetry-otlp) with your chosen protocol features alongside Logforth:

```shell
cargo add logforth-core logforth-append-opentelemetry
cargo add opentelemetry-otlp --no-default-features --features logs,http-proto,reqwest-blocking-client
```

```rust
use logforth_append_opentelemetry::OpentelemetryLogBuilder;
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

    let otlp = OpentelemetryLogBuilder::new("my_service", exporter)
        .label("service.name", "my_service")
        .build();

    let logger = LoggerBuilder::new()
        .dispatch(|d| {
            d.filter(LevelFilter::MoreSevereEqual(Level::Info))
                .append(otlp)
        })
        .build();

    logforth_core::info!(logger, ["port" = 8080], "server listening");
    logger.flush();
    Ok(())
}
```

## Record mapping and builder options

Each `Record` is projected onto an `opentelemetry_sdk::logs::SdkLogRecord`:

| `SdkLogRecord` field       | Source in Logforth                                                                                                                  |
| :------------------------- | :---------------------------------------------------------------------------------------------------------------------------------- |
| `timestamp`                | `Record::time()` (event creation time, preserved across `Async` queues and explicit `RecordBuilder::time`).                         |
| `observed_timestamp`       | `SystemTime::now()` captured when `OpentelemetryLog::append` processes the record.                                                  |
| `severity_number` / `text` | 1-to-1 mapping across all 24 `Level` variants (`Trace`..=`Fatal4` -> `Severity::Trace`..=`Severity::Fatal4`) and `Level::name()`.   |
| `body`                     | `AnyValue::String` from `Record::payload()` (omitted when empty), or custom `AnyValue` via `MakeBody` (such as `MakeBodyLayout`).   |
| `trace_context`            | Extracted from `Diagnostic` `("trace_id", "span_id")` (32- and 16-digit non-zero hex) and optional boolean `"sampled"`.             |
| `attributes`               | Present `module_path`, `file`, `line`, `column`, followed by typed `Record::key_values()` and unshadowed `Diagnostic` entries.      |

| `OpentelemetryLogBuilder` method | Effect                                                                                                                      |
| :------------------------------- | :-------------------------------------------------------------------------------------------------------------------------- |
| `new(name, log_exporter)`        | Configures the `InstrumentationScope` name and registers `log_exporter` (`impl LogExporter + 'static`) in a batch pipeline. |
| `label(key, value)`              | Adds a resource attribute (`opentelemetry::KeyValue`) merged onto `opentelemetry_sdk::Resource::builder()`.                 |
| `labels(iter)`                   | Adds multiple `(key, value)` resource attributes.                                                                           |
| `make_body(make_body)`           | Overrides how `SdkLogRecord` bodies (`AnyValue`) are constructed via a custom `MakeBody` implementation.                    |
| `build()`                        | Builds the `OpentelemetryLog` appender.                                                                                     |

`opentelemetry` and `opentelemetry_sdk` are re-exported at `logforth_append_opentelemetry::{opentelemetry, opentelemetry_sdk}` so callers do not need direct Cargo dependencies solely to name SDK traits or types.

### Sharing a provider and custom processors

Use `OpentelemetryLog::from_provider` when sharing one `SdkLoggerProvider` (for example with custom processors or `Resource` settings) across multiple appenders with distinct `InstrumentationScope` metadata, optionally attaching a custom body formatter via `OpentelemetryLog::with_make_body`. Appenders built with `from_provider` do not call `shutdown()` on `Drop`, so the caller manages provider shutdown (or lets `opentelemetry_sdk` shut down automatically when the last `SdkLoggerProvider` handle drops). If you only need custom scope metadata on a builder-managed provider, call `OpentelemetryLogBuilder::scope` before `build()`.

```rust
use logforth_append_opentelemetry::OpentelemetryLog;
use logforth_append_opentelemetry::opentelemetry::InstrumentationScope;
use logforth_append_opentelemetry::opentelemetry_sdk::logs::SdkLoggerProvider;

let provider = SdkLoggerProvider::builder().build();
let general = OpentelemetryLog::from_provider(
    provider.clone(),
    InstrumentationScope::builder("app").build(),
);
let billing = OpentelemetryLog::from_provider(
    provider.clone(),
    InstrumentationScope::builder("billing")
        .with_version("1.0.0")
        .build(),
);
```

## Trace correlation and operational notes

- **Trace-log correlation**: Pair `OpentelemetryLog` with [`logforth-diagnostic-fastrace`](https://crates.io/crates/logforth-diagnostic-fastrace) (`FastraceDiagnostic`) or any `Diagnostic` emitting `"trace_id"` (32-digit non-zero hex) and `"span_id"` (16-digit non-zero hex), plus optional boolean `"sampled"`, to populate `LogRecord::set_trace_context`. Explicit `Record::key_values()` entries always remain ordinary `attributes`.
- **Filter exporter transport targets at `DEBUG` / `TRACE`**: OpenTelemetry's re-entrancy suppression (`Context::enter_telemetry_suppressed_scope`) is thread-local to the SDK batch worker thread, so any `LogExporter` that dispatches network I/O onto dedicated threads or spawned async tasks runs outside that guard. When bridging global `log` output at `DEBUG` or `TRACE`, raise the threshold for your exporter's transport crates to `WARN` (for example, `reqwest` for OTLP/HTTP, or `h2`, `hyper`, `tonic`, and `tower` when `tracing/log` is active) to prevent exporter log amplification.
- **Flush before process exit**: `Append::flush` calls `SdkLoggerProvider::force_flush`, and `Drop` shuts down the provider. Because Rust does not drop `static` items on exit, call `logger.flush()` explicitly before shutdown when storing a `Logger` in a `static`.
- **Custom body construction (`MakeBody` vs. `MakeBodyLayout`)**: `MakeBody` is an open extension trait that can construct any `AnyValue` body (`String`, `Map`, `ListAny`, `Bytes`, or scalar) from `Record` and `Diagnostic`. Because `logforth_core::Layout::format` writes raw `Vec<u8>` bytes, the built-in `MakeBodyLayout` adapter emits `AnyValue::Bytes` (OTLP `bytes_value`, which backends such as Grafana Loki display as Base64); implement `MakeBody` directly when emitting UTF-8 `AnyValue::String` or structured `AnyValue` bodies.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-append-opentelemetry/0.5.0/logforth_append_opentelemetry/)
- [Logforth facade crate](https://docs.rs/logforth/0.31.0/logforth/)

## License

Licensed under the Apache License, Version 2.0.
