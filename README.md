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
[docs-url]: https://docs.rs/logforth
[license-badge]: https://img.shields.io/crates/l/logforth
[license-url]: LICENSE
[actions-badge]: https://github.com/fast/logforth/workflows/CI/badge.svg
[actions-url]: https://github.com/fast/logforth/actions?query=workflow%3ACI

## Overview

Logforth is a composable, multi-dispatch structured logging framework for Rust. Events flow through explicit `Logger` pipelines built from independent `Dispatch` branches, where each branch pairs its own filters and contextual diagnostics with formatted byte streams or protocol-native destinations without requiring a process-wide singleton.

Applications can emit typed key-value records directly through Logforth's native logging macros with zero optional features enabled, libraries can accept an injected `Logger` (defaulting to the zero-allocation `Logger::noop()`), and codebases using the [`log`](https://docs.rs/log/0.4.31/log/) facade can install Logforth as their global backend. Every component is also published as an independent crate over `logforth-core`; see [DESIGN.md](DESIGN.md) for architectural guidelines and [CHANGELOG.md](CHANGELOG.md) for release notes.

## Getting started

### Native structured logging

Native logging requires no optional Cargo features:

```shell
cargo add logforth
```

Build a `Logger` with one or more dispatch branches and emit structured events:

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

    let addr = "127.0.0.1:8080";
    logforth::error!(logger, "failed to load TLS certificate, falling back to plain HTTP");
    logforth::info!(logger, ["port" = 8080, "tls" = false], "listening on {addr}");
    logforth::debug!(logger, "filtered out before record construction");
    logger.flush();
}
```

### Interoperating with the `log` crate

Enable `starter-log` to collect records emitted through the `log` facade using a `RUST_LOG`-driven preset (defaulting to `error` when `RUST_LOG` is unset), or install any custom `LoggerBuilder` globally via `LogStarterExt`:

```shell
cargo add log
cargo add logforth --features starter-log
```

```rust
use logforth::starter_log::LogStarterExt;

fn main() {
    logforth::starter_log::stderr().install();

    log::info!(port = 8080; "server started");
    log::logger().flush();
}
```

For scoped or non-global `log` bridging, enable `bridge-log` and wrap a `Logger` in `logforth::bridge::log::LogBridge::new(logger)` (accessible via `log::info!(logger: bridge, ...)`).

## Composing pipelines

Dispatch branches isolate filtering, diagnostic context, layouts, and sinks so operational streams and human-readable console output coexist in one `Logger`:

```shell
cargo add logforth --features append-async,append-file,diagnostic-fastrace,filter-rustlog,layout-json,layout-text
```

```rust
use std::num::NonZeroUsize;

use logforth::Error;
use logforth::Logger;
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

fn build_logger() -> Result<Logger, Error> {
    let env_filter = RustLogFilterBuilder::from_default_env_or("info,my_app=debug")?.build();
    let json_file = FileBuilder::new("logs", "my_app")
        .filename_suffix("jsonl")
        .layout(JsonLayout::new().utc())
        .rollover_daily()
        .build()?;
    let async_audit = AsyncBuilder::new("logforth-audit")
        .max_buffered_records(NonZeroUsize::new(4096).unwrap())
        .append(json_file)
        .build()?;

    Ok(logforth::builder()
        .dispatch(|d| {
            d.filter(env_filter)
                .diagnostic(FastraceDiagnostic::new())
                .diagnostic(StaticDiagnostic::new([("service", "checkout")]))
                .append(async_audit)
        })
        .dispatch(|d| {
            d.filter(LevelFilter::MoreSevereEqual(Level::Warn))
                .append(Stderr::new().with_layout(TextLayout::new()))
        })
        .build())
}
```

## Components and feature flags

The `logforth` facade crate enables no optional features by default (`logforth-core` re-exports are always available). Enable only the features your application uses, or depend on the split crates directly when composing onto `logforth-core`:

| Area               | APIs                                                                                                                   | `logforth` feature               | Crate                                                                                          | Use                                                                                                                             |
| :----------------- | :--------------------------------------------------------------------------------------------------------------------- | :------------------------------- | :--------------------------------------------------------------------------------------------- | :------------------------------------------------------------------------------------------------------------------------------ |
| Core               | `Logger`, `LoggerBuilder`, `DispatchBuilder`, `trace!`..`fatal!`, `log!`                                               | *(always enabled)*               | [`logforth-core`](https://docs.rs/logforth-core)                                               | Pipeline builder, 24 OpenTelemetry-aligned severity levels, borrowed/owned `kv` model, `ErrorSink`.                             |
|                    | [`Stdout`], [`Stderr`], [`Testing`], `PlainTextLayout`, `LevelFilter`, [`StaticDiagnostic`], [`ThreadLocalDiagnostic`] | *(always enabled)*               | [`logforth-core`](https://docs.rs/logforth-core)                                               | Zero-dependency console/test sinks, plain-text layout, level filter, and static or thread-local MDC.                            |
|                    | `kv::ValueOwned::from_serde`, `serde::Serialize` on `kv` types                                                         | `serde`                          | [`logforth-core`](https://docs.rs/logforth-core)                                               | Capture `serde::Serialize` values into structured `ValueOwned` trees without coupling to `log`.                                 |
| Appenders          | [`Async`]                                                                                                              | `append-async`                   | [`logforth-append-async`](https://docs.rs/logforth-append-async)                               | Single-worker background queue decoupling caller threads from I/O with linearizable `flush`.                                    |
|                    | [`File`]                                                                                                               | `append-file`                    | [`logforth-append-file`](https://docs.rs/logforth-append-file)                                 | Single-file or direct-write time- and size-rotated log files with retention pruning.                                            |
|                    | [`FastraceEvent`]                                                                                                      | `append-fastrace`                | [`logforth-append-fastrace`](https://docs.rs/logforth-append-fastrace)                         | Record log events on the active sampled [`fastrace`](https://docs.rs/fastrace/0.7.19/fastrace/) span.                           |
|                    | [`Journald`]                                                                                                           | `append-journald`                | [`logforth-append-journald`](https://docs.rs/logforth-append-journald)                         | Native Unix datagram sink for `systemd-journald` (`cfg(unix)`, with Linux `memfd` fallback).                                    |
|                    | [`OpentelemetryLog`]                                                                                                   | `append-opentelemetry`           | [`logforth-append-opentelemetry`](https://docs.rs/logforth-append-opentelemetry)               | Export structured `SdkLogRecord` batches with trace correlation via any `LogExporter`.                                          |
|                    | [`SocketSyslog`], [`PosixSyslog`]                                                                                      | `append-syslog`                  | [`logforth-append-syslog`](https://docs.rs/logforth-append-syslog)                             | RFC 3164/5424 syslog over UDP, TCP, TCP+TLS, and Unix sockets, plus Unix POSIX `syslog(3)`.                                     |
| Layouts            | [`TextLayout`]                                                                                                         | `layout-text`                    | [`logforth-layout-text`](https://docs.rs/logforth-layout-text)                                 | Single-line human-readable text with timezone-aware timestamps and ANSI severity colors.                                        |
|                    | [`LogfmtLayout`]                                                                                                       | `layout-logfmt`                  | [`logforth-layout-logfmt`](https://docs.rs/logforth-layout-logfmt)                             | Single-line `key=value` [`logfmt`](https://brandur.org/logfmt) records.                                                         |
|                    | [`JsonLayout`]                                                                                                         | `layout-json`                    | [`logforth-layout-json`](https://docs.rs/logforth-layout-json)                                 | Single-line JSON objects isolating structured fields under `kvs` and `diags`.                                                   |
|                    | [`GoogleCloudLoggingLayout`]                                                                                           | `layout-google-cloud-logging`    | [`logforth-layout-google-cloud-logging`](https://docs.rs/logforth-layout-google-cloud-logging) | Structured JSON with Cloud Trace correlation and label routing for Google Cloud Logging.                                        |
| Filters            | [`RustLogFilter`]                                                                                                      | `filter-rustlog`                 | [`logforth-filter-rustlog`](https://docs.rs/logforth-filter-rustlog)                           | Module-prefix and fallback filtering driven by `RUST_LOG` directives across all 24 levels.                                      |
| Diagnostics        | [`FastraceDiagnostic`]                                                                                                 | `diagnostic-fastrace`            | [`logforth-diagnostic-fastrace`](https://docs.rs/logforth-diagnostic-fastrace)                 | Stamp `"trace_id"`, `"span_id"`, and `"sampled"` from active [`fastrace`](https://docs.rs/fastrace/0.7.19/fastrace/) spans.     |
|                    | [`TaskLocalDiagnostic`], `FutureExt`                                                                                   | `diagnostic-task-local`          | [`logforth-diagnostic-task-local`](https://docs.rs/logforth-diagnostic-task-local)             | Runtime-agnostic task-local key-value scopes attached to any `Future`.                                                          |
| Bridges & starters | [`LogBridge`]                                                                                                          | `bridge-log`, `bridge-log-serde` | [`logforth-bridge-log`](https://docs.rs/logforth-bridge-log)                                   | `log::Log` adapter forwarding `log` records and `log::kv` pairs into a `Logger`.                                                |
|                    | [`starter_log`], `LogStarterExt`                                                                                       | `starter-log`                    | [`logforth`](https://docs.rs/logforth)                                                         | `RUST_LOG` presets and `.install()` starter pack (`bridge-log`, `filter-rustlog`, `append-file`, `layout-text`, `layout-json`). |

[`Stdout`]: https://docs.rs/logforth/*/logforth/append/struct.Stdout.html
[`Stderr`]: https://docs.rs/logforth/*/logforth/append/struct.Stderr.html
[`Testing`]: https://docs.rs/logforth/*/logforth/append/struct.Testing.html
[`Async`]: https://docs.rs/logforth/*/logforth/append/struct.Async.html
[`File`]: https://docs.rs/logforth/*/logforth/append/struct.File.html
[`FastraceEvent`]: https://docs.rs/logforth/*/logforth/append/struct.FastraceEvent.html
[`Journald`]: https://docs.rs/logforth/*/logforth/append/struct.Journald.html
[`OpentelemetryLog`]: https://docs.rs/logforth/*/logforth/append/struct.OpentelemetryLog.html
[`SocketSyslog`]: https://docs.rs/logforth/*/logforth/append/struct.SocketSyslog.html
[`PosixSyslog`]: https://docs.rs/logforth/*/logforth/append/struct.PosixSyslog.html
[`TextLayout`]: https://docs.rs/logforth/*/logforth/layout/struct.TextLayout.html
[`LogfmtLayout`]: https://docs.rs/logforth/*/logforth/layout/struct.LogfmtLayout.html
[`JsonLayout`]: https://docs.rs/logforth/*/logforth/layout/struct.JsonLayout.html
[`GoogleCloudLoggingLayout`]: https://docs.rs/logforth/*/logforth/layout/struct.GoogleCloudLoggingLayout.html
[`RustLogFilter`]: https://docs.rs/logforth-filter-rustlog/*/logforth_filter_rustlog/struct.RustLogFilter.html
[`StaticDiagnostic`]: https://docs.rs/logforth/*/logforth/diagnostic/struct.StaticDiagnostic.html
[`ThreadLocalDiagnostic`]: https://docs.rs/logforth/*/logforth/diagnostic/struct.ThreadLocalDiagnostic.html
[`FastraceDiagnostic`]: https://docs.rs/logforth/*/logforth/diagnostic/struct.FastraceDiagnostic.html
[`TaskLocalDiagnostic`]: https://docs.rs/logforth/*/logforth/diagnostic/struct.TaskLocalDiagnostic.html
[`LogBridge`]: https://docs.rs/logforth-bridge-log/0.4.1/logforth_bridge_log/struct.LogBridge.html
[`starter_log`]: https://docs.rs/logforth/*/logforth/starter_log/index.html

### Standalone protocol and format crates

Two standalone libraries in this workspace do not depend on `logforth-core` and can be used independently by any Rust project:

* [`logforth-logfmt`](https://docs.rs/logforth-logfmt): `#![no_std]` (`alloc`-only), dependency-free [`logfmt`](https://brandur.org/logfmt) encoder and zero-copy decoder.
* [`logforth-syslog`](https://docs.rs/logforth-syslog): RFC 3164 and RFC 5424 message formatters, UDP/TCP/TLS/Unix socket senders, and Unix POSIX `syslog(3)` bindings.

## Extension points and conventions

* **Custom extensions**: Implement [`Append`], [`Layout`], [`Filter`], [`Diagnostic`], or [`ErrorSink`] on `logforth-core` to add custom destinations, wire formats, filters, contextual metadata, or operational error handlers.
* **Byte-stream layouts vs. structured sinks**: Stream and syslog sinks (`Stdout`, `Stderr`, `Testing`, `File`, and optionally `SocketSyslog` and `PosixSyslog`) format message bytes through a `Layout`, whereas decorator and protocol-native sinks (`Async`, `FastraceEvent`, `Journald`, and `OpentelemetryLog` via `MakeBody`) consume structured `Record` and `Diagnostic` fields directly without an intermediate text layout.
* **Key-value naming**: Keys prefixed with `logforth.` are reserved by Logforth (for example, `"logforth.log_target"` routes explicit `log` target overrides into `RustLogFilter`), and well-known keys such as `"trace_id"`, `"span_id"`, and `"sampled"` coordinate trace context across diagnostics, layouts, and appenders; see [DESIGN.md](DESIGN.md#appendix-key-value-naming-conventions) for the full specification.

[`Append`]: https://docs.rs/logforth-core/*/logforth_core/append/trait.Append.html
[`Layout`]: https://docs.rs/logforth-core/*/logforth_core/layout/trait.Layout.html
[`Filter`]: https://docs.rs/logforth-core/*/logforth_core/filter/trait.Filter.html
[`Diagnostic`]: https://docs.rs/logforth-core/*/logforth_core/diagnostic/trait.Diagnostic.html
[`ErrorSink`]: https://docs.rs/logforth-core/*/logforth_core/error/trait.ErrorSink.html

## Minimum Rust version policy

This crate is built against the latest stable release, and its minimum supported rustc version is 1.91.0.

The policy is that the minimum Rust version required to use this crate can be increased in minor version updates. For example, if Logforth 1.0 requires Rust 1.60.0, then Logforth 1.0.z for all values of z will also require Rust 1.60.0 or newer. However, Logforth 1.y for y > 0 may require a newer minimum version of Rust.

## License and Origin

This project is licensed under [Apache License, Version 2.0](LICENSE).

The name `Logforth` comes from an antonym of the [`Logback`](https://logback.qos.ch/) project, and may also be read as a homophone of "log force".
