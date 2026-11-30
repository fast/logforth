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
[docs-url]: https://docs.rs/logforth/0.30.1/logforth/
[license-badge]: https://img.shields.io/crates/l/logforth
[license-url]: LICENSE
[actions-badge]: https://github.com/fast/logforth/workflows/CI/badge.svg
[actions-url]: https://github.com/fast/logforth/actions?query=workflow%3ACI

Logforth is a composable structured logging framework for Rust. Configure multiple dispatches in a single logger to route different modules or log levels to console streams, rotating files, journald, syslog, or OpenTelemetry.

## Getting started

### Native structured logging

```shell
cargo add logforth
```

```rust
use logforth::append;
use logforth::record::Level;
use logforth::record::LevelFilter;

fn main() {
    let logger = logforth::builder()
        .dispatch(|d| {
            d.filter(LevelFilter::MoreSevereEqual(Level::Error))
                .append(append::Stderr::new())
        })
        .dispatch(|d| {
            d.filter(LevelFilter::MoreSevereEqual(Level::Info))
                .append(append::Stdout::new())
        })
        .build();

    // Written to both stderr and stdout:
    logforth::error!(logger, "failed to load config, using defaults");
    // Written to stdout only:
    logforth::info!(logger, ["port" = 8080, "tls" = false], "server listening");
    // Filtered out by both dispatches:
    logforth::debug!(logger, "request headers validated");

    logger.flush();
}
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
    log::logger().flush();
}
```

Custom pipelines can also be installed as the global `log` backend:

```rust
use logforth::append;
use logforth::starter_log::LogStarterExt;

fn main() {
    logforth::builder()
        .dispatch(|d| d.append(append::Stderr::new()))
        .install();

    log::info!("routed through a custom Logforth pipeline");
    log::logger().flush();
}
```

## Composing pipelines

Combine independent dispatches to pair console warnings with background JSON file rotation and trace correlation:

```shell
cargo add logforth --features append-async,append-file,diagnostic-fastrace,filter-rustlog,layout-json,layout-text
```

```rust
use std::num::NonZeroUsize;

use logforth::append::Stderr;
use logforth::append::asynchronous::AsyncBuilder;
use logforth::append::file::FileBuilder;
use logforth::diagnostic::FastraceDiagnostic;
use logforth::diagnostic::StaticDiagnostic;
use logforth::filter::rustlog::RustLogFilterBuilder;
use logforth::layout::JsonLayout;
use logforth::layout::TextLayout;
use logforth::record::Level;
use logforth::record::LevelFilter;

fn main() -> Result<(), logforth::Error> {
    let env_filter = RustLogFilterBuilder::from_default_env_or("info")?.build();
    let json_file = FileBuilder::new("logs", "my_app")
        .filename_suffix("jsonl")
        .layout(JsonLayout::new().utc())
        .rollover_daily()
        .build()?;
    let async_file = AsyncBuilder::new("logforth-file")
        .max_buffered_records(NonZeroUsize::new(4096).unwrap())
        .append(json_file)
        .build()?;

    let logger = logforth::builder()
        // Dispatch 1: write RUST_LOG-filtered JSON logs with trace context to daily files in the background.
        .dispatch(|d| {
            d.filter(env_filter)
                .diagnostic(FastraceDiagnostic::new())
                .diagnostic(StaticDiagnostic::new([("service", "checkout")]))
                .append(async_file)
        })
        // Dispatch 2: print warnings and errors as colored text to stderr.
        .dispatch(|d| {
            d.filter(LevelFilter::MoreSevereEqual(Level::Warn))
                .append(Stderr::new().with_layout(TextLayout::new()))
        })
        .build();

    // Written only to the JSON log file because stderr requires Warn or higher:
    logforth::info!(logger, ["order_id" = 42], "order accepted");

    // Written to both the JSON log file and stderr:
    logforth::warn!(logger, ["order_id" = 42, "retry" = 1], "payment gateway slow");

    // Filtered out by default; set `RUST_LOG=debug` to write it to the JSON log file:
    logforth::debug!(logger, "raw gateway payload validated");

    logger.flush();
    Ok(())
}
```

## Built-in components and feature flags

`logforth` enables no optional features by default. Enable only the components your application uses:

| Category    | APIs                                      | Feature                          | Use                                                                              |
| :---------- | :---------------------------------------- | :------------------------------- | :------------------------------------------------------------------------------- |
| Core APIs   | [`Logger`], [`Record`], [`kv`], [`info!`] | *built-in*                       | Build loggers and emit structured records with key-value fields.                 |
|             | [`ValueOwned::from_serde`]                | `serde`                          | Convert `serde::Serialize` values into [`kv`] fields and serialize [`kv`] types. |
| Appenders   | [`Stdout`], [`Stderr`], [`Testing`]       | *built-in*                       | Write formatted lines to standard output, standard error, or test output.        |
|             | [`File`]                                  | `append-file`                    | Write to a single file or time- and size-rotated log files.                      |
|             | [`Async`]                                 | `append-async`                   | Offload downstream appender I/O onto a background worker thread.                 |
|             | [`Journald`]                              | `append-journald`                | Send structured log entries directly to `systemd-journald` on Unix.              |
|             | [`SocketSyslog`], [`PosixSyslog`]         | `append-syslog`                  | Send logs to local or remote syslog daemons.                                     |
|             | [`OpentelemetryLog`]                      | `append-opentelemetry`           | Export structured OpenTelemetry log batches with trace correlation.              |
|             | [`FastraceEvent`]                         | `append-fastrace`                | Attach log records as events on active [`fastrace`] spans.                       |
| Layouts     | [`PlainTextLayout`]                       | *built-in*                       | Minimal uncolored single-line text output.                                       |
|             | [`TextLayout`]                            | `layout-text`                    | Human-readable single-line text with timestamps and ANSI colors.                 |
|             | [`LogfmtLayout`]                          | `layout-logfmt`                  | Single-line `key=value` [`logfmt`] output.                                       |
|             | [`JsonLayout`]                            | `layout-json`                    | Single-line JSON output.                                                         |
|             | [`GoogleCloudLoggingLayout`]              | `layout-google-cloud-logging`    | Structured JSON output for Google Cloud Logging.                                 |
| Filters     | [`LevelFilter`]                           | *built-in*                       | Filter records by severity threshold.                                            |
|             | [`RustLogFilter`]                         | `filter-rustlog`                 | Filter by module or target prefix using `RUST_LOG` directives.                   |
| Diagnostics | [`StaticDiagnostic`]                      | *built-in*                       | Attach process-wide key-value fields such as service name or version.            |
|             | [`ThreadLocalDiagnostic`]                 | *built-in*                       | Attach scoped key-value fields on the current thread.                            |
|             | [`TaskLocalDiagnostic`]                   | `diagnostic-task-local`          | Attach scoped key-value fields to an async `Future`.                             |
|             | [`FastraceDiagnostic`]                    | `diagnostic-fastrace`            | Attach trace and span IDs from active [`fastrace`] spans.                        |
| Bridges     | [`starter_log`]                           | `starter-log`                    | Quick-start presets for installing Logforth as the global [`log`] backend.       |
|             | [`LogBridge`]                             | `bridge-log`, `bridge-log-serde` | Forward [`log`] records and `log::kv` fields into a `Logger`.                    |

[`Logger`]: https://docs.rs/logforth/0.30.1/logforth/struct.Logger.html
[`Record`]: https://docs.rs/logforth/0.30.1/logforth/record/struct.Record.html
[`kv`]: https://docs.rs/logforth/0.30.1/logforth/kv/index.html
[`info!`]: https://docs.rs/logforth/0.30.1/logforth/macro.info.html
[`ValueOwned::from_serde`]: https://docs.rs/logforth/0.30.1/logforth/kv/struct.ValueOwned.html#method.from_serde
[`Stdout`]: https://docs.rs/logforth/0.30.1/logforth/append/struct.Stdout.html
[`Stderr`]: https://docs.rs/logforth/0.30.1/logforth/append/struct.Stderr.html
[`Testing`]: https://docs.rs/logforth/0.30.1/logforth/append/struct.Testing.html
[`File`]: https://docs.rs/logforth/0.30.1/logforth/append/struct.File.html
[`Async`]: https://docs.rs/logforth/0.30.1/logforth/append/struct.Async.html
[`Journald`]: https://docs.rs/logforth/0.30.1/logforth/append/struct.Journald.html
[`SocketSyslog`]: https://docs.rs/logforth/0.30.1/logforth/append/struct.SocketSyslog.html
[`PosixSyslog`]: https://docs.rs/logforth/0.30.1/logforth/append/struct.PosixSyslog.html
[`OpentelemetryLog`]: https://docs.rs/logforth/0.30.1/logforth/append/struct.OpentelemetryLog.html
[`FastraceEvent`]: https://docs.rs/logforth/0.30.1/logforth/append/struct.FastraceEvent.html
[`PlainTextLayout`]: https://docs.rs/logforth/0.30.1/logforth/layout/struct.PlainTextLayout.html
[`TextLayout`]: https://docs.rs/logforth/0.30.1/logforth/layout/struct.TextLayout.html
[`LogfmtLayout`]: https://docs.rs/logforth/0.30.1/logforth/layout/struct.LogfmtLayout.html
[`JsonLayout`]: https://docs.rs/logforth/0.30.1/logforth/layout/struct.JsonLayout.html
[`GoogleCloudLoggingLayout`]: https://docs.rs/logforth/0.30.1/logforth/layout/struct.GoogleCloudLoggingLayout.html
[`LevelFilter`]: https://docs.rs/logforth/0.30.1/logforth/record/enum.LevelFilter.html
[`RustLogFilter`]: https://docs.rs/logforth/0.30.1/logforth/filter/struct.RustLogFilter.html
[`StaticDiagnostic`]: https://docs.rs/logforth/0.30.1/logforth/diagnostic/struct.StaticDiagnostic.html
[`ThreadLocalDiagnostic`]: https://docs.rs/logforth/0.30.1/logforth/diagnostic/struct.ThreadLocalDiagnostic.html
[`TaskLocalDiagnostic`]: https://docs.rs/logforth/0.30.1/logforth/diagnostic/struct.TaskLocalDiagnostic.html
[`FastraceDiagnostic`]: https://docs.rs/logforth/0.30.1/logforth/diagnostic/struct.FastraceDiagnostic.html
[`starter_log`]: https://docs.rs/logforth/0.30.1/logforth/starter_log/index.html
[`LogBridge`]: https://docs.rs/logforth-bridge-log/0.4.1/logforth_bridge_log/struct.LogBridge.html
[`fastrace`]: https://docs.rs/fastrace/0.7.19/fastrace/
[`logfmt`]: https://brandur.org/logfmt
[`log`]: https://docs.rs/log/0.4.31/log/

* Stream-based appenders such as `Stdout` and `File` format records through a `Layout`, whereas structured appenders such as `Journald` and `OpentelemetryLog` encode record fields directly.
* Keys prefixed with `logforth.` are reserved by Logforth, and well-known keys such as `trace_id` and `span_id` propagate trace context across diagnostics, layouts, and appenders; see [DESIGN.md](DESIGN.md#appendix-key-value-naming-conventions) for the full naming conventions.

## Extending Logforth

* Implement [`Append`], [`Layout`], [`Filter`], [`Diagnostic`], or [`ErrorSink`] to add custom destinations, formats, filters, or context sources.
* Every component is also published as an individual `logforth-*` crate over [`logforth-core`], alongside standalone [`logforth-logfmt`] and [`logforth-syslog`] libraries.
* Browse the API reference on [docs.rs/logforth][docs-url], architectural guidelines in [DESIGN.md](DESIGN.md), and release notes in [CHANGELOG.md](CHANGELOG.md).

[`Append`]: https://docs.rs/logforth-core/0.4.0/logforth_core/append/trait.Append.html
[`Layout`]: https://docs.rs/logforth-core/0.4.0/logforth_core/layout/trait.Layout.html
[`Filter`]: https://docs.rs/logforth-core/0.4.0/logforth_core/filter/trait.Filter.html
[`Diagnostic`]: https://docs.rs/logforth-core/0.4.0/logforth_core/diagnostic/trait.Diagnostic.html
[`ErrorSink`]: https://docs.rs/logforth-core/0.4.0/logforth_core/error/trait.ErrorSink.html
[`logforth-core`]: https://docs.rs/logforth-core/0.4.0/logforth_core/
[`logforth-logfmt`]: https://docs.rs/logforth-logfmt/0.1.0/logforth_logfmt/
[`logforth-syslog`]: https://docs.rs/logforth-syslog/0.1.0/logforth_syslog/

## Minimum Rust version policy

This crate is built against the latest stable release, and its minimum supported rustc version is 1.91.0.

The policy is that the minimum Rust version required to use this crate can be increased in minor version updates. For example, if Logforth 1.0 requires Rust 1.60.0, then Logforth 1.0.z for all values of z will also require Rust 1.60.0 or newer. However, Logforth 1.y for y > 0 may require a newer minimum version of Rust.

## License and Origin

This project is licensed under [Apache License, Version 2.0](LICENSE).

The name `Logforth` comes from an antonym of the [`Logback`](https://logback.qos.ch/) project, and may also be read as a homophone of "log force".
