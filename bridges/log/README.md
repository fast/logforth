# Logforth `log` Bridge

`logforth-bridge-log` provides [`LogBridge`](https://docs.rs/logforth-bridge-log/0.6.0/logforth_bridge_log/struct.LogBridge.html), the [`log::Log`](https://docs.rs/log/0.4.35/log/trait.Log.html) adapter underlying Logforth's [`log`](https://crates.io/crates/log) integration.

> **Recommended usage**: Most applications do not need to depend on `logforth-bridge-log` or construct `LogBridge` directly. Enable the `starter-log` feature on the [`logforth`](https://crates.io/crates/logforth) facade crate and use [`logforth::starter_log`](https://docs.rs/logforth/0.32.0/logforth/starter_log/index.html) instead:
>
> ```shell
> cargo add logforth --features starter-log
> cargo add log
> ```
>
> ```rust,ignore
> fn main() {
>     // Preset driven by `RUST_LOG` (defaults to `error` when unset; run with `RUST_LOG=info` for info logs):
>     logforth::starter_log::stderr().install();
>     log::error!(port = 8080; "failed to bind listener");
>     log::info!(port = 8080; "server started");
> }
> ```

Depend on `logforth-bridge-log` directly only when composing split `logforth-*` crates onto `logforth-core` without the `logforth` facade, or when passing an explicit `LogBridge` to `log::info!(logger: bridge, ...)`.

## Quick start

```shell
cargo add logforth-core logforth-bridge-log
```

```rust,no_run
use logforth_bridge_log::LogBridge;
use logforth_bridge_log::log;
use logforth_core::LoggerBuilder;
use logforth_core::append::Stderr;
use logforth_core::filter::LevelFilter;
use logforth_core::record::Level;

fn main() -> Result<(), logforth_core::error::Error> {
    let logger = LoggerBuilder::new()
        .filter(LevelFilter::MoreSevereEqual(Level::Info))
        .append(Stderr::default())
        .build();

    LogBridge::new(logger).try_install()?;
    log::info!("server started");
    Ok(())
}
```

When routing individual call sites with `log::info!(logger: bridge, ...)` without installing a global logger, ensure the process-wide `log::max_level()` ceiling (which defaults to `Off`) covers the bridge's active levels via `log::set_max_level(log::max_level().max(bridge.max_level()))`.

`log` is re-exported at `logforth_bridge_log::log` so callers do not need a direct Cargo dependency solely to name `log::LevelFilter` or related types.

## Mapping semantics

Each `log::Level` maps 1-to-1 to the corresponding `logforth_core::record::Level`:

| `log::Level` | `logforth_core::record::Level` |
| :----------- | :----------------------------- |
| `Error`      | `Level::Error`                 |
| `Warn`       | `Level::Warn`                  |
| `Info`       | `Level::Info`                  |
| `Debug`      | `Level::Debug`                 |
| `Trace`      | `Level::Trace`                 |

- **Level pre-check**: `Log::enabled` checks `Logger::enabled(level)`; target-prefix and diagnostic filters still run on the pipeline and per-appender `Filtered` wrappers.
- **Target mapping (`Record::module_path()`)**: `LogBridge` maps `log::Record::target()` directly onto `Record::module_path()` (preserving `'static` provenance when equal to `log::Record::module_path_static()`, mapping an empty target to `None`, and keeping `Record::file()` and `Record::line()` pointing at the physical source location) without injecting synthetic key-value fields.
- **Source location (`column` absent in `log`)**: `log::Record` carries `module_path`, `file`, and `line`, with no column number. Bridged records leave `Record::column()` as `None`, which renders as `:0` (`filename:line:0`) in `PlainTextLayout`, `TextLayout`, and `LogfmtLayout`, omits `"column"` in `JsonLayout`, and omits `"code.column.number"` in `OpentelemetryLog`.
- **Structured `log::kv` pairs and `serde` feature**: Primitives (`null`, `bool`, integers, floats, `char`) and borrowed strings are forwarded directly. Enable the optional `serde` Cargo feature to preserve nested maps, lists, byte buffers (such as `serde_bytes`), and enum variants captured with `:serde`; without `serde`, complex values (`:?`, `:%`, and `:err` when `log/kv_std` is enabled) format into strings via `Display`.
- **No-op `Log::flush`**: `log::logger().flush()` does nothing. To drain buffered sinks before exit, keep `AsyncGuard` in `main` or call `SdkLoggerProvider::shutdown`.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-bridge-log/0.6.0/logforth_bridge_log/)
- [`logforth::starter_log` documentation](https://docs.rs/logforth/0.32.0/logforth/starter_log/index.html)

## License

Licensed under the Apache License, Version 2.0.
