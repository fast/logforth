# Logforth

[![Crates.io][crates-badge]][crates-url]
[![Documentation][docs-badge]][docs-url]
[![MSRV 1.91][msrv-badge]](https://www.whatrustisit.com)
[![Apache 2.0 licensed][license-badge]][license-url]
[![Build Status][actions-badge]][actions-url]

[crates-badge]: https://img.shields.io/crates/v/logforth.svg
[crates-url]: https://crates.io/crates/logforth
[docs-badge]: https://docs.rs/logforth/badge.svg
[msrv-badge]: https://img.shields.io/badge/MSRV-1.91-green?logo=rust
[docs-url]: https://docs.rs/logforth/0.33.0/logforth/
[license-badge]: https://img.shields.io/crates/l/logforth
[license-url]: LICENSE
[actions-badge]: https://github.com/fast/logforth/workflows/CI/badge.svg
[actions-url]: https://github.com/fast/logforth/actions?query=workflow%3ACI

Logforth is a structured logging framework for Rust built around composable logger pipelines.

A logger pipeline combines pipeline-wide filters and contexts with ordered appenders and appender combinators (`Filtered`, `WithContext`, `Async`). The same call site can send terse alerts to the terminal, detailed JSON lines to rotated files, and structured events to telemetry backends like OpenTelemetry without duplicating logging code.

Loggers are ordinary values rather than a mandatory global singleton. Applications and libraries can pass separate `Logger` instances to subsystems or tests, or install one globally to collect [`log`] records from the wider Rust ecosystem.

## Getting started

### Native structured logging

Logforth is self-contained for structured logging with no mandatory external dependencies.

Add it to your `Cargo.toml` with `layout-text` for human-readable timestamps and optional ANSI colors:

```shell
cargo add logforth --features layout-text
```

The native logging macros take a `Logger` directly:

```rust
use logforth::append::Stderr;
use logforth::layout::text::TextLayout;

fn main() {
    let logger = logforth::builder()
        .append(Stderr::new().layout(TextLayout::new()))
        .build();

    logforth::info!(logger, ["port" = 8080, "tls" = false], "server listening");
}
```

The line written to standard error will look like this (pass `.color(true)` or `.color(logforth::layout::text::color::stderr())` on `TextLayout` to enable ANSI severity colors):

```text
2024-08-11T22:44:57.172105+08:00   INFO server: main.rs:9:5 server listening port=8080 tls=false
```

### Composing pipelines

Combine multiple appenders and `Filtered` combinators to write all events to daily-rotated JSON files while printing only warnings and above to standard error:

```shell
cargo add logforth --features append-file,layout-json,layout-text
```

```rust
use logforth::append::Filtered;
use logforth::append::Stderr;
use logforth::append::file::FileBuilder;
use logforth::error::Error;
use logforth::filter::LevelFilter;
use logforth::layout::json::JsonLayout;
use logforth::layout::text::TextLayout;
use logforth::record::Level;

fn main() -> Result<(), Error> {
    let json_file = FileBuilder::new("logs", "checkout")
        .filename_suffix("jsonl")
        .layout(JsonLayout::new())
        .rollover_daily()
        .build()?;

    let stderr = Stderr::new().layout(TextLayout::new());

    let logger = logforth::builder()
        .append(json_file)
        .append(Filtered::new(stderr).filter(LevelFilter::MoreSevereEqual(Level::Warn)))
        .build();

    logforth::info!(logger, ["order_id" = 42], "order accepted");
    logforth::warn!(logger, ["order_id" = 42, "retry" = 1], "payment gateway slow");

    Ok(())
}
```

Only `payment gateway slow` appears on standard error, while `logs/checkout.<date>.jsonl` records both events:

```json
{"timestamp":"2024-08-11T22:44:57.172246+08:00","level":"INFO","module_path":"checkout","file":"src/main.rs","line":25,"column":5,"message":"order accepted","attributes":{"order_id":42}}
{"timestamp":"2024-08-11T22:44:57.172310+08:00","level":"WARN","module_path":"checkout","file":"src/main.rs","line":26,"column":5,"message":"payment gateway slow","attributes":{"order_id":42,"retry":1}}
```

### Working with the `log` crate

Enable `starter-log` to collect logs emitted through the [`log`] crate with `RUST_LOG` filtering:

```shell
cargo add log
cargo add logforth --features starter-log
```

```rust
fn main() {
    logforth::starter_log::stderr().install();

    log::info!(port = 8080; "server started");
}
```

Run with `RUST_LOG=info cargo run` (`RUST_LOG` defaults to `error` when unset).

Custom pipelines can also be installed as the global `log` backend:

```rust
use logforth::append::Stderr;
use logforth::starter_log::LogStarterExt;

fn main() {
    logforth::builder()
        .append(Stderr::new())
        .install();

    log::info!("routed through a custom Logforth pipeline");
}
```

## Examples

Runnable end-to-end scenarios live in the [`examples`](examples) workspace crate.

## Built-in components and feature flags

`logforth` enables no optional features by default. Enable only the components your application uses:

| Category  | APIs                                                                  | Feature                          | Use                                                                              |
| :-------- | :-------------------------------------------------------------------- | :------------------------------- | :------------------------------------------------------------------------------- |
| Core APIs | [`Logger`], [`Record`], [`kv`], [`info!`]                             | *built-in*                       | Build loggers and emit structured records with key-values.                       |
|           | [`ValueOwned::from_serde`], `kv::serde`                               | `serde`                          | Convert `serde::Serialize` values into [`kv`] values and serialize [`kv`] types. |
| Appenders | [`Stdout`], [`Stderr`], [`Testing`], `Filtered`, `WithContext`        | *built-in*                       | Write formatted lines or compose per-appender filters and contexts.              |
|           | [`File`]                                                              | `append-file`                    | Write to a single file or time- and size-rotated log files.                      |
|           | [`Async`], [`AsyncGuard`]                                             | `append-async`                   | Offload downstream appender I/O onto a background worker thread.                 |
|           | [`Journald`]                                                          | `append-journald`                | Send structured log entries directly to `systemd-journald` on Unix.              |
|           | [`SocketSyslog`], [`PosixSyslog`]                                     | `append-syslog`                  | Send logs to local or remote syslog daemons.                                     |
|           | [`OpenTelemetryLog`]                                                  | `append-opentelemetry`           | Export structured OpenTelemetry log batches with trace correlation.              |
|           | [`FastraceEvent`]                                                     | `append-fastrace`                | Attach log records as events on active [`fastrace`] spans.                       |
| Layouts   | [`PlainTextLayout`]                                                   | *built-in*                       | Minimal uncolored text output.                                                   |
|           | [`TextLayout`]                                                        | `layout-text`                    | Human-readable text with timestamps and optional ANSI colors.                    |
|           | [`LogfmtLayout`]                                                      | `layout-logfmt`                  | Single-line `key=value` [`logfmt`] output.                                       |
|           | [`JsonLayout`]                                                        | `layout-json`                    | Single-line JSON output.                                                         |
|           | [`GoogleCloudLoggingLayout`]                                          | `layout-google-cloud-logging`    | Structured JSON output for Google Cloud Logging.                                 |
| Filters   | [`LevelFilter`]                                                       | *built-in*                       | Filter records by severity threshold.                                            |
|           | [`RustLogFilter`]                                                     | `filter-rustlog`                 | Filter by module path prefix using `RUST_LOG` directives.                        |
| Contexts  | [`ContextFields`]                                                     | *built-in*                       | Attach owned context fields such as service name or version.                     |
|           | [`ThreadLocalContext`]                                                | *built-in*                       | Attach scoped context fields on the current thread.                              |
|           | [`TaskLocalContext`]                                                  | *built-in*                       | Attach scoped context fields to an async `Future`.                               |
|           | [`BaggageContext`]                                                    | `context-baggage`                | Read selected string fields from the current request baggage.                    |
|           | [`FastraceContext`]                                                   | `context-fastrace`               | Attach trace and span IDs from active [`fastrace`] spans.                        |
| Errors    | [`Error`], [`ErrorSink`], [`StderrErrorSink`], [`BlackHoleErrorSink`] | *built-in*                       | Route internal operational errors to stderr or a silent no-op sink.              |
| Bridges   | [`starter_log`]                                                       | `starter-log`                    | Quick-start presets for installing Logforth as the global [`log`] backend.       |
|           | [`LogBridge`]                                                         | `bridge-log`, `bridge-log-serde` | Forward [`log`] records and `log::kv` fields into a `Logger`.                    |

[`Logger`]: https://docs.rs/logforth/0.33.0/logforth/struct.Logger.html
[`Record`]: https://docs.rs/logforth/0.33.0/logforth/record/struct.Record.html
[`kv`]: https://docs.rs/logforth/0.33.0/logforth/kv/index.html
[`info!`]: https://docs.rs/logforth/0.33.0/logforth/macro.info.html
[`ValueOwned::from_serde`]: https://docs.rs/logforth/0.33.0/logforth/kv/struct.ValueOwned.html#method.from_serde
[`Stdout`]: https://docs.rs/logforth/0.33.0/logforth/append/struct.Stdout.html
[`Stderr`]: https://docs.rs/logforth/0.33.0/logforth/append/struct.Stderr.html
[`Testing`]: https://docs.rs/logforth/0.33.0/logforth/append/struct.Testing.html
[`File`]: https://docs.rs/logforth/0.33.0/logforth/append/file/struct.File.html
[`Async`]: https://docs.rs/logforth/0.33.0/logforth/append/asynchronous/struct.Async.html
[`AsyncGuard`]: https://docs.rs/logforth/0.33.0/logforth/append/asynchronous/struct.AsyncGuard.html
[`Journald`]: https://docs.rs/logforth/0.33.0/logforth/append/journald/struct.Journald.html
[`SocketSyslog`]: https://docs.rs/logforth/0.33.0/logforth/append/syslog/struct.SocketSyslog.html
[`PosixSyslog`]: https://docs.rs/logforth/0.33.0/logforth/append/syslog/struct.PosixSyslog.html
[`OpenTelemetryLog`]: https://docs.rs/logforth/0.33.0/logforth/append/opentelemetry/struct.OpenTelemetryLog.html
[`FastraceEvent`]: https://docs.rs/logforth/0.33.0/logforth/append/fastrace/struct.FastraceEvent.html
[`PlainTextLayout`]: https://docs.rs/logforth/0.33.0/logforth/layout/struct.PlainTextLayout.html
[`TextLayout`]: https://docs.rs/logforth/0.33.0/logforth/layout/text/struct.TextLayout.html
[`LogfmtLayout`]: https://docs.rs/logforth/0.33.0/logforth/layout/logfmt/struct.LogfmtLayout.html
[`JsonLayout`]: https://docs.rs/logforth/0.33.0/logforth/layout/json/struct.JsonLayout.html
[`GoogleCloudLoggingLayout`]: https://docs.rs/logforth/0.33.0/logforth/layout/google_cloud_logging/struct.GoogleCloudLoggingLayout.html
[`LevelFilter`]: https://docs.rs/logforth/0.33.0/logforth/filter/enum.LevelFilter.html
[`RustLogFilter`]: https://docs.rs/logforth/0.33.0/logforth/filter/rustlog/struct.RustLogFilter.html
[`ContextFields`]: https://docs.rs/logforth/0.33.0/logforth/context/struct.ContextFields.html
[`ThreadLocalContext`]: https://docs.rs/logforth/0.33.0/logforth/context/struct.ThreadLocalContext.html
[`TaskLocalContext`]: https://docs.rs/logforth/0.33.0/logforth/context/struct.TaskLocalContext.html
[`BaggageContext`]: contexts/baggage/README.md
[`FastraceContext`]: https://docs.rs/logforth/0.33.0/logforth/context/fastrace/struct.FastraceContext.html
[`Error`]: https://docs.rs/logforth/0.33.0/logforth/error/struct.Error.html
[`StderrErrorSink`]: https://docs.rs/logforth/0.33.0/logforth/error/struct.StderrErrorSink.html
[`BlackHoleErrorSink`]: https://docs.rs/logforth/0.33.0/logforth/error/struct.BlackHoleErrorSink.html
[`starter_log`]: https://docs.rs/logforth/0.33.0/logforth/starter_log/index.html
[`LogBridge`]: https://docs.rs/logforth/0.33.0/logforth/bridge/log/struct.LogBridge.html
[`fastrace`]: https://docs.rs/fastrace/0.7.19/fastrace/
[`logfmt`]: https://brandur.org/logfmt
[`log`]: https://docs.rs/log/0.4.35/log/

- Stream-based appenders such as `Stdout` and `File` format records through a `Layout`, whereas structured appenders such as `Journald` and `OpenTelemetryLog` encode record fields directly.
- Well-known keys such as `trace_id` and `span_id` propagate trace context across contexts, layouts, and appenders; see [DESIGN.md](DESIGN.md#appendix-key-value-naming-conventions) for the full naming conventions.

## Extending Logforth

- Implement [`Append`], [`Layout`], [`Filter`], [`Context`], or [`ErrorSink`] to add custom destinations, formats, filters, or context sources.
- Peripheral components are also published as individual `logforth-*` crates over [`logforth-core`], alongside standalone [`logforth-logfmt`] and [`logforth-syslog`] libraries.
- Browse the API reference on [docs.rs/logforth][docs-url], architectural guidelines in [DESIGN.md](DESIGN.md), and release notes in [CHANGELOG.md](CHANGELOG.md).

[`Append`]: https://docs.rs/logforth-core/0.7.0/logforth_core/append/trait.Append.html
[`Layout`]: https://docs.rs/logforth-core/0.7.0/logforth_core/layout/trait.Layout.html
[`Filter`]: https://docs.rs/logforth-core/0.7.0/logforth_core/filter/trait.Filter.html
[`Context`]: https://docs.rs/logforth-core/0.7.0/logforth_core/context/trait.Context.html
[`ErrorSink`]: https://docs.rs/logforth-core/0.7.0/logforth_core/error/trait.ErrorSink.html
[`logforth-core`]: https://docs.rs/logforth-core/0.7.0/logforth_core/
[`logforth-logfmt`]: https://docs.rs/logforth-logfmt/0.2.0/logforth_logfmt/
[`logforth-syslog`]: https://docs.rs/logforth-syslog/0.3.0/logforth_syslog/

## Minimum Rust version policy

This crate is built against the latest stable release, and its minimum supported rustc version is 1.91.0.

The policy is that the minimum Rust version required to use this crate can be increased in minor version updates. For example, if Logforth 1.0 requires Rust 1.91.0, then Logforth 1.0.z for all values of z will also require Rust 1.91.0 or newer. However, Logforth 1.y for y > 0 may require a newer minimum version of Rust.

## License and Origin

This project is licensed under [Apache License, Version 2.0](LICENSE).

The name `Logforth` comes from an antonym of the [`Logback`](https://logback.qos.ch/) project, and may also be read as a homophone of "log force".
