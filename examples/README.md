# Logforth Examples

Runnable, self-contained examples covering common questions when building applications and libraries with Logforth.

Each example lives under [`src/`](src) as an independent binary target over the `logforth` facade crate with its required features enabled in [`Cargo.toml`](Cargo.toml). Run any scenario from the workspace root with:

```shell
cargo run -p examples --example <name>
```

## How to ...

- **How to accept a `Logger` in a library without requiring a global logger?** See [`library_logger.rs`](src/library_logger.rs).
- **How to coordinate multiple channel `Logger`s over shared appenders with a shutdown guard?** See [`multi_logger_pipeline.rs`](src/multi_logger_pipeline.rs).
- **How to give each module its own default log level while still honoring `RUST_LOG`?** See [`per_module_logger.rs`](src/per_module_logger.rs).
- **How to route `log` crate records and native `logforth` events into one pipeline?** See [`log_bridge.rs`](src/log_bridge.rs).
- **How to propagate request context across concurrent async tasks?** See [`task_local_context.rs`](src/task_local_context.rs).
- **How to correlate logs with `fastrace` spans and record warnings as span events?** See [`trace_correlation.rs`](src/trace_correlation.rs).
- **How to dynamically enable `DEBUG` logs for flagged requests while keeping `INFO` globally?** See [`dynamic_filter.rs`](src/dynamic_filter.rs).
- **How to log `serde` structs and redact sensitive fields in a custom `Layout`?** See [`redact_layout.rs`](src/redact_layout.rs).
- **How to capture and assert structured log records in tests?** See [`testing_capture.rs`](src/testing_capture.rs).
- **How to give log records deterministic timestamps with a custom `Clock`?** See [`custom_clock.rs`](src/custom_clock.rs).
- **How to export structured logs and active trace context to OpenTelemetry?** See [`opentelemetry_basic.rs`](src/opentelemetry_basic.rs).
- **How to share a tuned OpenTelemetry `SdkLoggerProvider` across process-global channels with explicit shutdown?** See [`opentelemetry_shared_provider.rs`](src/opentelemetry_shared_provider.rs).
