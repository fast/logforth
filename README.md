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
[docs-url]: https://docs.rs/logforth/0.31.0/logforth/
[license-badge]: https://img.shields.io/crates/l/logforth
[license-url]: LICENSE
[actions-badge]: https://github.com/fast/logforth/workflows/CI/badge.svg
[actions-url]: https://github.com/fast/logforth/actions?query=workflow%3ACI

Logforth is a structured logging framework for Rust built around composable logger pipelines.

A logger pipeline consists of one or more dispatches, each of which filters, enriches, and routes log records to one or more appenders. The same call site can send terse alerts to the terminal, detailed JSON lines to rotated files, and structured events to telemetry backends like OpenTelemetry without duplicating logging code.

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
        .dispatch(|d| d.append(Stderr::new().with_layout(TextLayout::new())))
        .build();

    logforth::info!(logger, ["port" = 8080, "tls" = false], "server listening");
}
```

The line written to standard error will look like this (pass `.color(true)` or `.color(logforth::layout::text::color::stderr())` on `TextLayout` to enable ANSI severity colors):

```text
2024-08-11T22:44:57.172105+08:00   INFO server: main.rs:9:5 server listening port=8080 tls=false
```

### Composing pipelines

Combine independent dispatches to write all events to daily-rotated JSON files while printing only warnings and above to standard error:

```shell
cargo add logforth --features append-file,layout-json,layout-text
```

```rust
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

    let stderr = Stderr::new().with_layout(TextLayout::new());

    let logger = logforth::builder()
        .dispatch(|d| d.append(json_file))
        .dispatch(|d| {
            d.filter(LevelFilter::MoreSevereEqual(Level::Warn))
                .append(stderr)
        })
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

Custom pipelines can also be installed as the global `log` backend:

```rust
use logforth::append::Stderr;
use logforth::starter_log::LogStarterExt;

fn main() {
    logforth::builder()
        .dispatch(|d| d.append(Stderr::new()))
        .install();

    log::info!("routed through a custom Logforth pipeline");
}
```

## Examples

Runnable end-to-end scenarios live in the [`examples`](examples) workspace crate.

## Built-in components and feature flags

`logforth` enables no optional features by default. Enable only the components your application uses:

| Category    | APIs                                                                  | Feature                          | Use                                                                              |
| :---------- | :-------------------------------------------------------------------- | :------------------------------- | :------------------------------------------------------------------------------- |
| Core APIs   | [`Logger`], [`Record`], [`kv`], [`info!`]                             | *built-in*                       | Build loggers and emit structured records with key-value fields.                 |
|             | [`ValueOwned::from_serde`], `kv::serde`                               | `serde`                          | Convert `serde::Serialize` values into [`kv`] fields and serialize [`kv`] types. |
| Appenders   | [`Stdout`], [`Stderr`], [`Testing`]                                   | *built-in*                       | Write formatted lines to standard output, standard error, or test output.        |
|             | [`File`]                                                              | `append-file`                    | Write to a single file or time- and size-rotated log files.                      |
|             | [`Async`], [`AsyncGuard`]                                             | `append-async`                   | Offload downstream appender I/O onto a background worker thread.                 |
|             | [`Journald`]                                                          | `append-journald`                | Send structured log entries directly to `systemd-journald` on Unix.              |
|             | [`SocketSyslog`], [`PosixSyslog`]                                     | `append-syslog`                  | Send logs to local or remote syslog daemons.                                     |
|             | [`OpentelemetryLog`]                                                  | `append-opentelemetry`           | Export structured OpenTelemetry log batches with trace correlation.              |
|             | [`FastraceEvent`]                                                     | `append-fastrace`                | Attach log records as events on active [`fastrace`] spans.                       |
| Layouts     | [`PlainTextLayout`]                                                   | *built-in*                       | Minimal uncolored text output.                                                   |
|             | [`TextLayout`]                                                        | `layout-text`                    | Human-readable text with timestamps and optional ANSI colors.                    |
|             | [`LogfmtLayout`]                                                      | `layout-logfmt`                  | Single-line `key=value` [`logfmt`] output.                                       |
|             | [`JsonLayout`]                                                        | `layout-json`                    | Single-line JSON output.                                                         |
|             | [`GoogleCloudLoggingLayout`]                                          | `layout-google-cloud-logging`    | Structured JSON output for Google Cloud Logging.                                 |
| Filters     | [`LevelFilter`]                                                       | *built-in*                       | Filter records by severity threshold.                                            |
|             | [`RustLogFilter`]                                                     | `filter-rustlog`                 | Filter by module or target prefix using `RUST_LOG` directives.                   |
| Diagnostics | [`StaticDiagnostic`]                                                  | *built-in*                       | Attach fixed key-value fields such as service name or version.                   |
|             | [`ThreadLocalDiagnostic`]                                             | *built-in*                       | Attach scoped key-value fields on the current thread.                            |
|             | [`TaskLocalDiagnostic`]                                               | `diagnostic-task-local`          | Attach scoped key-value fields to an async `Future`.                             |
|             | [`FastraceDiagnostic`]                                                | `diagnostic-fastrace`            | Attach trace and span IDs from active [`fastrace`] spans.                        |
| Errors      | [`Error`], [`ErrorSink`], [`StderrErrorSink`], [`BlackHoleErrorSink`] | *built-in*                       | Route internal operational errors to stderr or a silent no-op sink.              |
| Bridges     | [`starter_log`]                                                       | `starter-log`                    | Quick-start presets for installing Logforth as the global [`log`] backend.       |
|             | [`LogBridge`]                                                         | `bridge-log`, `bridge-log-serde` | Forward [`log`] records and `log::kv` fields into a `Logger`.                    |

[`Logger`]: https://docs.rs/logforth/0.31.0/logforth/struct.Logger.html
[`Record`]: https://docs.rs/logforth/0.31.0/logforth/record/struct.Record.html
[`kv`]: https://docs.rs/logforth/0.31.0/logforth/kv/index.html
[`info!`]: https://docs.rs/logforth/0.31.0/logforth/macro.info.html
[`ValueOwned::from_serde`]: https://docs.rs/logforth/0.31.0/logforth/kv/struct.ValueOwned.html#method.from_serde
[`Stdout`]: https://docs.rs/logforth/0.31.0/logforth/append/struct.Stdout.html
[`Stderr`]: https://docs.rs/logforth/0.31.0/logforth/append/struct.Stderr.html
[`Testing`]: https://docs.rs/logforth/0.31.0/logforth/append/struct.Testing.html
[`File`]: https://docs.rs/logforth-append-file/0.5.0/logforth_append_file/struct.File.html
[`Async`]: https://docs.rs/logforth-append-async/0.5.0/logforth_append_async/struct.Async.html
[`AsyncGuard`]: https://docs.rs/logforth-append-async/0.5.0/logforth_append_async/struct.AsyncGuard.html
[`Journald`]: https://docs.rs/logforth-append-journald/0.5.0/logforth_append_journald/struct.Journald.html
[`SocketSyslog`]: https://docs.rs/logforth-append-syslog/0.5.0/logforth_append_syslog/struct.SocketSyslog.html
[`PosixSyslog`]: https://docs.rs/logforth-append-syslog/0.5.0/logforth_append_syslog/struct.PosixSyslog.html
[`OpentelemetryLog`]: https://docs.rs/logforth-append-opentelemetry/0.5.0/logforth_append_opentelemetry/struct.OpentelemetryLog.html
[`FastraceEvent`]: https://docs.rs/logforth-append-fastrace/0.5.0/logforth_append_fastrace/struct.FastraceEvent.html
[`PlainTextLayout`]: https://docs.rs/logforth/0.31.0/logforth/layout/struct.PlainTextLayout.html
[`TextLayout`]: https://docs.rs/logforth-layout-text/0.5.0/logforth_layout_text/struct.TextLayout.html
[`LogfmtLayout`]: https://docs.rs/logforth-layout-logfmt/0.5.0/logforth_layout_logfmt/struct.LogfmtLayout.html
[`JsonLayout`]: https://docs.rs/logforth-layout-json/0.5.0/logforth_layout_json/struct.JsonLayout.html
[`GoogleCloudLoggingLayout`]: https://docs.rs/logforth-layout-google-cloud-logging/0.5.0/logforth_layout_google_cloud_logging/struct.GoogleCloudLoggingLayout.html
[`LevelFilter`]: https://docs.rs/logforth/0.31.0/logforth/filter/enum.LevelFilter.html
[`RustLogFilter`]: https://docs.rs/logforth-filter-rustlog/0.5.0/logforth_filter_rustlog/struct.RustLogFilter.html
[`StaticDiagnostic`]: https://docs.rs/logforth/0.31.0/logforth/diagnostic/struct.StaticDiagnostic.html
[`ThreadLocalDiagnostic`]: https://docs.rs/logforth/0.31.0/logforth/diagnostic/struct.ThreadLocalDiagnostic.html
[`TaskLocalDiagnostic`]: https://docs.rs/logforth-diagnostic-task-local/0.5.0/logforth_diagnostic_task_local/struct.TaskLocalDiagnostic.html
[`FastraceDiagnostic`]: https://docs.rs/logforth-diagnostic-fastrace/0.5.0/logforth_diagnostic_fastrace/struct.FastraceDiagnostic.html
[`Error`]: https://docs.rs/logforth/0.31.0/logforth/error/struct.Error.html
[`StderrErrorSink`]: https://docs.rs/logforth/0.31.0/logforth/error/struct.StderrErrorSink.html
[`BlackHoleErrorSink`]: https://docs.rs/logforth/0.31.0/logforth/error/struct.BlackHoleErrorSink.html
[`starter_log`]: https://docs.rs/logforth/0.31.0/logforth/starter_log/index.html
[`LogBridge`]: https://docs.rs/logforth-bridge-log/0.5.0/logforth_bridge_log/struct.LogBridge.html
[`fastrace`]: https://docs.rs/fastrace/0.7.19/fastrace/
[`logfmt`]: https://brandur.org/logfmt
[`log`]: https://docs.rs/log/0.4.31/log/

* Stream-based appenders such as `Stdout` and `File` format records through a `Layout`, whereas structured appenders such as `Journald` and `OpentelemetryLog` encode record fields directly.
* Keys prefixed with `logforth.` are reserved by Logforth, and well-known keys such as `trace_id` and `span_id` propagate trace context across diagnostics, layouts, and appenders; see [DESIGN.md](DESIGN.md#appendix-key-value-naming-conventions) for the full naming conventions.

## Extending Logforth

* Implement [`Append`], [`Layout`], [`Filter`], [`Diagnostic`], or [`ErrorSink`] to add custom destinations, formats, filters, or context sources.
* Peripheral components are also published as individual `logforth-*` crates over [`logforth-core`], alongside standalone [`logforth-logfmt`] and [`logforth-syslog`] libraries.
* Browse the API reference on [docs.rs/logforth][docs-url], architectural guidelines in [DESIGN.md](DESIGN.md), and release notes in [CHANGELOG.md](CHANGELOG.md).

[`Append`]: https://docs.rs/logforth-core/0.5.0/logforth_core/append/trait.Append.html
[`Layout`]: https://docs.rs/logforth-core/0.5.0/logforth_core/layout/trait.Layout.html
[`Filter`]: https://docs.rs/logforth-core/0.5.0/logforth_core/filter/trait.Filter.html
[`Diagnostic`]: https://docs.rs/logforth-core/0.5.0/logforth_core/diagnostic/trait.Diagnostic.html
[`ErrorSink`]: https://docs.rs/logforth-core/0.5.0/logforth_core/error/trait.ErrorSink.html
[`logforth-core`]: https://docs.rs/logforth-core/0.5.0/logforth_core/
[`logforth-logfmt`]: https://docs.rs/logforth-logfmt/0.1.0/logforth_logfmt/
[`logforth-syslog`]: https://docs.rs/logforth-syslog/0.1.0/logforth_syslog/

## Minimum Rust version policy

This crate is built against the latest stable release, and its minimum supported rustc version is 1.91.0.

The policy is that the minimum Rust version required to use this crate can be increased in minor version updates. For example, if Logforth 1.0 requires Rust 1.60.0, then Logforth 1.0.z for all values of z will also require Rust 1.60.0 or newer. However, Logforth 1.y for y > 0 may require a newer minimum version of Rust.

## License and Origin

This project is licensed under [Apache License, Version 2.0](LICENSE).

The name `Logforth` comes from an antonym of the [`Logback`](https://logback.qos.ch/) project, and may also be read as a homophone of "log force".
