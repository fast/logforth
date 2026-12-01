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
>     log::logger().flush();
> }
> ```

Depend on `logforth-bridge-log` directly only when composing split `logforth-*` crates onto `logforth-core` without the `logforth` facade, or when passing an explicit `LogBridge` to `log::info!(logger: bridge, ...)`.

## Direct usage (with `logforth-core`)

```rust,no_run
use logforth_bridge_log::LogBridge;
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
    log::logger().flush();
    Ok(())
}
```

When routing individual call sites with `log::info!(logger: bridge, ...)` without installing a global logger, ensure the process-wide `log::max_level()` ceiling (which defaults to `Off`) covers the bridge's active levels via `log::set_max_level(log::max_level().max(bridge.max_level()))`.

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
- **Explicit target overrides**: When `record.target()` equals `record.module_path()` (the default for `log::info!(...)`), `Record::logger_name()` remains unset and `Record::module_path()` carries the caller module. When an explicit `target: "..."` differs from `module_path`, `LogBridge` sets `Record::logger_name()` so `logforth-filter-rustlog`, layouts, and `OpentelemetryLog` observe the custom target while keeping `Record::module_path()` intact. Keep the `Logger` wrapped by a global `LogBridge` unnamed if per-crate `module_path` rules (such as `hyper=warn`) should match default `log` calls.
- **Structured `log::kv` pairs and `serde` feature**: Primitives (`null`, `bool`, integers, floats, `char`) and borrowed strings are forwarded without per-field heap allocations. Enable the optional `serde` Cargo feature (`log/kv_serde` + `logforth-core/serde`) to preserve nested maps, lists, byte buffers (such as `serde_bytes`), and enum variants captured with `:serde`; without `serde`, complex values (`:?`, `:%`, and `:err` when `log/kv_std` is enabled) format into strings via `Display`.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-bridge-log/0.5.0/logforth_bridge_log/)
- [`logforth::starter_log` documentation](https://docs.rs/logforth/0.31.0/logforth/starter_log/index.html)

## License

Licensed under the Apache License, Version 2.0.
