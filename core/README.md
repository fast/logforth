# Logforth Core

`logforth-core` provides the core logging pipeline, structured [`Record`] and [`kv`] model, native logging macros, operational [`Error`] handling, and extension traits. Build pipelines with [`Logger`], [`LoggerBuilder`], and [`DispatchBuilder`], and extend them through [`Append`], [`Layout`], [`Filter`], [`Diagnostic`], and [`ErrorSink`].

[`Logger`]: https://docs.rs/logforth-core/0.5.0/logforth_core/struct.Logger.html
[`LoggerBuilder`]: https://docs.rs/logforth-core/0.5.0/logforth_core/struct.LoggerBuilder.html
[`DispatchBuilder`]: https://docs.rs/logforth-core/0.5.0/logforth_core/struct.DispatchBuilder.html
[`Record`]: https://docs.rs/logforth-core/0.5.0/logforth_core/record/struct.Record.html
[`kv`]: https://docs.rs/logforth-core/0.5.0/logforth_core/kv/index.html
[`Error`]: https://docs.rs/logforth-core/0.5.0/logforth_core/error/struct.Error.html
[`Append`]: https://docs.rs/logforth-core/0.5.0/logforth_core/append/trait.Append.html
[`Layout`]: https://docs.rs/logforth-core/0.5.0/logforth_core/layout/trait.Layout.html
[`Filter`]: https://docs.rs/logforth-core/0.5.0/logforth_core/filter/trait.Filter.html
[`Diagnostic`]: https://docs.rs/logforth-core/0.5.0/logforth_core/diagnostic/trait.Diagnostic.html
[`ErrorSink`]: https://docs.rs/logforth-core/0.5.0/logforth_core/error/trait.ErrorSink.html

Most applications should depend on the [`logforth`](https://crates.io/crates/logforth) facade crate, which re-exports `logforth-core` and wires optional appender, layout, filter, diagnostic, and ecosystem bridge crates behind feature flags. Depend on `logforth-core` directly when implementing a custom `Append`, `Layout`, `Filter`, `Diagnostic`, or `ErrorSink`, accepting an injected `Logger` in a library, or composing split `logforth-*` crates without the facade.

## Quick start

`logforth-core` carries zero mandatory third-party dependencies and includes built-in console/test appenders (`Stdout`, `Stderr`, `Testing`), `PlainTextLayout`, `LevelFilter`, `StaticDiagnostic`, `ThreadLocalDiagnostic`, and `StderrErrorSink` / `BlackHoleErrorSink`:

```shell
cargo add logforth-core
```

```rust
use logforth_core::Logger;
use logforth_core::append;
use logforth_core::filter::LevelFilter;
use logforth_core::record::Level;

fn build_logger() -> Logger {
    logforth_core::builder()
        .dispatch(|d| {
            d.filter(LevelFilter::MoreSevereEqual(Level::Info))
                .append(append::Stdout::default())
        })
        .build()
}

let logger = build_logger();
logforth_core::info!(logger, ["port" = 8080, "tls" = true], "server listening");
```

Libraries that accept an optional logger from callers can store a `Logger` directly and default to the zero-allocation `Logger::noop()` handle when logging is disabled.

## Compose split crates

Applications that depend on `logforth-core` directly compose filters, diagnostics, layouts, and appenders from individual `logforth-*` crates:

- A filter crate exports a type implementing `logforth_core::filter::Filter`; pass it to `DispatchBuilder::filter`.
- A diagnostic crate exports a type implementing `logforth_core::diagnostic::Diagnostic`; pass it to `DispatchBuilder::diagnostic`.
- A layout crate exports a type implementing `logforth_core::layout::Layout`; pass it to byte-stream appenders such as `Stdout::with_layout` or `FileBuilder::layout`.
- An appender crate exports a type implementing `logforth_core::append::Append`; pass it to `DispatchBuilder::append`.

```shell
cargo add logforth-core logforth-filter-rustlog logforth-layout-json
```

```rust,ignore
use logforth_core::Logger;
use logforth_core::append::Stderr;
use logforth_core::error::Error;
use logforth_filter_rustlog::RustLogFilterBuilder;
use logforth_layout_json::JsonLayout;

fn build_json_logger() -> Result<Logger, Error> {
    let filter = RustLogFilterBuilder::from_default_env_or("info")?.build();
    let appender = Stderr::new().with_layout(JsonLayout::new());

    Ok(logforth_core::builder()
        .dispatch(|d| d.filter(filter).append(appender))
        .build())
}
```

## Feature flags

`logforth-core` enables no features by default:

- `serde`: adds `ValueOwned::from_serde`, `ValueOwned::try_from_serde`, and `kv::serde` to capture `serde::Serialize` values as eager `ValueOwned` snapshots or lazy structured fields and message arguments, and implements `serde::Serialize` across `kv` types.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-core/0.5.0/logforth_core/)
- [Logforth facade crate](https://docs.rs/logforth/0.31.0/logforth/)

## Minimum Rust version policy

This crate is built against the latest stable release, and its minimum supported rustc version is 1.91.0.

The policy is that the minimum Rust version required to use this crate can be increased in minor version updates. For example, if `logforth-core` 1.0 requires Rust 1.91.0, then `logforth-core` 1.0.z for all values of z will also require Rust 1.91.0 or newer. However, `logforth-core` 1.y for y > 0 may require a newer minimum version of Rust.

## License

Licensed under the Apache License, Version 2.0.
