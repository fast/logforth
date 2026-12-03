# Logforth `log` Bridge

`logforth-bridge-log` provides [`LogBridge`](https://docs.rs/logforth-bridge-log/0.5.0/logforth_bridge_log/struct.LogBridge.html), the [`log::Log`](https://docs.rs/log/0.4.31/log/trait.Log.html) adapter underlying Logforth's [`log`](https://crates.io/crates/log) integration.

> **Recommended usage**: Most applications do not need to depend on `logforth-bridge-log` or construct `LogBridge` directly. Enable the `starter-log` feature on the [`logforth`](https://crates.io/crates/logforth) facade crate and use [`logforth::starter_log`](https://docs.rs/logforth/0.31.0/logforth/starter_log/index.html) instead:
>
> ```shell
> cargo add logforth --features starter-log
> cargo add log
> ```
>
> ```rust,ignore
> fn main() {
>     // Preset driven by `RUST_LOG` (or call `.install()` on any `logforth::builder()`):
>     logforth::starter_log::stderr().install();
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
use logforth_core::record::Level;
use logforth_core::record::LevelFilter;

fn main() -> Result<(), logforth_core::Error> {
    let logger = LoggerBuilder::new()
        .dispatch(|d| {
            d.filter(LevelFilter::MoreSevereEqual(Level::Info))
                .append(Stderr::default())
        })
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

- **Conservative pre-check**: `Log::enabled` delegates to `Logger::enabled(level)`, pruning levels disabled across every dispatch branch while deferring target-prefix or diagnostic filtering to each branch.
- **Explicit target overrides (`"logforth.log_target"`)**: When `record.target()` equals `record.module_path()` (the default for `log::info!(...)`), no extra key-value is added and `Record::module_path()` carries the caller module. When an explicit `target: "..."` differs from `module_path`, `LogBridge` prepends `"logforth.log_target"` so `logforth-filter-rustlog` matches the custom target while keeping `Record::module_path()` intact.
- **Source location (`column` absent in `log`)**: `log::Record` carries `module_path`, `file`, and `line`, with no column number. Bridged records therefore leave `Record::column()` as `None`, which renders as `:0` (`filename:line:0`) in `PlainTextLayout`, `TextLayout`, and `LogfmtLayout` and omits `"column"` in `JsonLayout` and `OpentelemetryLog`.
- **Structured `log::kv` pairs and `serde` feature**: Primitives (`null`, `bool`, integers, floats, `char`) and borrowed strings are forwarded without per-field heap allocations. Enable the optional `serde` Cargo feature (`log/kv_serde` + `logforth-core/serde`) to preserve nested maps, lists, byte buffers (such as `serde_bytes`), and enum variants captured with `:serde`; without `serde`, complex values (`:?`, `:%`, and `:err` when `log/kv_std` is enabled) format into strings via `Display`.
- **No-op `Log::flush`**: `LogBridge::flush` is a no-op because `Logger` is a non-owning emission handle; retain sink lifecycle handles (such as `AsyncGuard` or `SdkLoggerProvider`) in `main` when asynchronous or batching sinks must drain before process exit.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-bridge-log/0.5.0/logforth_bridge_log/)
- [`logforth::starter_log` documentation](https://docs.rs/logforth/0.31.0/logforth/starter_log/index.html)

## License

Licensed under the Apache License, Version 2.0.
