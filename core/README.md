# Logforth Core

`logforth-core` provides the core logging pipeline, structured [`Record`] and [`kv`] model, operational [`Error`] handling, and extension traits. Build pipelines with [`Logger`] and [`LoggerBuilder`], compose per-output policies with `append::Filtered` and `append::WithContext`, and extend them through [`Append`], [`Layout`], [`Filter`], [`Context`], and [`ErrorSink`].

[`Logger`]: https://docs.rs/logforth-core/0.8.0/logforth_core/struct.Logger.html
[`LoggerBuilder`]: https://docs.rs/logforth-core/0.8.0/logforth_core/struct.LoggerBuilder.html
[`Record`]: https://docs.rs/logforth-core/0.8.0/logforth_core/record/struct.Record.html
[`kv`]: https://docs.rs/logforth-core/0.8.0/logforth_core/kv/index.html
[`Error`]: https://docs.rs/logforth-core/0.8.0/logforth_core/error/struct.Error.html
[`Append`]: https://docs.rs/logforth-core/0.8.0/logforth_core/append/trait.Append.html
[`Layout`]: https://docs.rs/logforth-core/0.8.0/logforth_core/layout/trait.Layout.html
[`Filter`]: https://docs.rs/logforth-core/0.8.0/logforth_core/filter/trait.Filter.html
[`Context`]: https://docs.rs/logforth-core/0.8.0/logforth_core/context/trait.Context.html
[`ErrorSink`]: https://docs.rs/logforth-core/0.8.0/logforth_core/error/trait.ErrorSink.html

Most applications should depend on the [`logforth`](https://crates.io/crates/logforth) facade crate, which provides the native logging macros (`logforth::info!`, `logforth::error!`, etc.), re-exports `logforth-core`, and wires optional appender, layout, filter, context, and ecosystem bridge crates behind feature flags. Depend on `logforth-core` directly when implementing a custom `Append`, `Layout`, `Filter`, `Context`, or `ErrorSink`, accepting an injected `Logger` in a library, or composing split `logforth-*` crates without the facade.

## Quick start

`logforth-core` carries zero mandatory third-party dependencies and includes built-in console/test appenders (`Stdout`, `Stderr`, `Testing`), `PlainTextLayout`, `LevelFilter`, `ContextFields`, `ThreadLocalContext`, `TaskLocalContext`, and `StderrErrorSink` / `BlackHoleErrorSink`:

```shell
cargo add logforth-core
```

```rust
use logforth_core::LoggerBuilder;
use logforth_core::append::Stdout;
use logforth_core::filter::LevelFilter;
use logforth_core::kv::Key;
use logforth_core::kv::Value;
use logforth_core::record::Level;
use logforth_core::record::Message;
use logforth_core::record::RecordBuilder;

fn main() {
    let logger = LoggerBuilder::new()
        .filter(LevelFilter::MoreSevereEqual(Level::Info))
        .append(Stdout::new())
        .build();

    let attrs = [
        (Key::new("port"), Value::u64(8080)),
        (Key::new("tls"), Value::bool(true)),
    ];
    let record = RecordBuilder::now()
        .level(Level::Info)
        .attributes(&attrs)
        .message(Message::new("server listening"))
        .build();
    logger.log(&record);
}
```

Libraries that accept an optional logger from callers can store a `Logger` directly and default to the zero-allocation `Logger::noop()` handle when logging is disabled.

## Compose split crates

Applications that depend on `logforth-core` directly compose filters, contexts, layouts, and appenders from individual `logforth-*` crates:

- A filter crate exports a type implementing `logforth_core::filter::Filter`; pass it to `LoggerBuilder::filter` or `append::Filtered::filter`.
- A context crate exports a type implementing `logforth_core::context::Context`; pass it to `LoggerBuilder::context`, `Logger::with_context`, or `append::WithContext::context`.
- A layout crate exports a type implementing `logforth_core::layout::Layout`; pass it to byte-stream appenders such as `Stdout::layout` or `FileBuilder::layout`.
- An appender crate exports a type implementing `logforth_core::append::Append`; pass it to `LoggerBuilder::append`.

```shell
cargo add logforth-core logforth-filter-rustlog logforth-layout-json
```

```rust
use logforth_core::Logger;
use logforth_core::LoggerBuilder;
use logforth_core::append::Stderr;
use logforth_core::error::Error;
use logforth_filter_rustlog::RustLogFilterBuilder;
use logforth_layout_json::JsonLayout;

fn build_json_logger() -> Result<Logger, Error> {
    let filter = RustLogFilterBuilder::from_default_env_or("info")?.build();
    let appender = Stderr::new().layout(JsonLayout::new());

    Ok(LoggerBuilder::new()
        .filter(filter)
        .append(appender)
        .build())
}
```

## Feature flags

`logforth-core` enables no features by default:

- `serde`: adds `ValueOwned::from_serde`, `ValueOwned::try_from_serde`, and `kv::serde` to capture `serde::Serialize` values as eager `ValueOwned` snapshots or lazy key-values and message arguments, and implements `serde::Serialize` for `record::Message` and `kv` types.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-core/0.8.0/logforth_core/)
- [Logforth facade crate](https://docs.rs/logforth/0.34.0/logforth/)

## License

Licensed under the Apache License, Version 2.0.
