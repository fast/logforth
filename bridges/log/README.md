# Logforth `log` Bridge

`logforth-bridge-log` provides [`LogBridge`](https://docs.rs/logforth-bridge-log/latest/logforth_bridge_log/struct.LogBridge.html), a [`log::Log`](https://docs.rs/log/latest/log/trait.Log.html) adapter that forwards records from the standard [`log`](https://crates.io/crates/log) facade into an explicit `logforth_core::Logger`.

Most applications can enable this crate through the [`logforth`](https://crates.io/crates/logforth) facade crate with the `starter-log` or `bridge-log` feature (exposed as `logforth::bridge::log::LogBridge`). Depend on `logforth-bridge-log` directly when composing split `logforth-*` crates onto `logforth-core`.

## Quick start

```shell
cargo add logforth-core logforth-bridge-log log
```

### Install as the global `log` logger

`LogBridge::install` (or fallible `LogBridge::try_install`) registers the bridge with `log::set_boxed_logger` and synchronizes `log::set_max_level` with `LogBridge::max_level`:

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
    log::info!(port = 8080; "server started");
    log::logger().flush();
    Ok(())
}
```

### Route call sites to an explicit `LogBridge`

Pass `logger: bridge` to `log` macros to route records without installing a global logger. Because `log` macros gate all call sites against the process-wide `log::max_level()` ceiling (which defaults to `Off`), ensure `log::max_level()` covers the bridge's active levels (for example with `log::set_max_level(log::max_level().max(bridge.max_level()))`):

```rust
use logforth_bridge_log::LogBridge;
use logforth_core::LoggerBuilder;
use logforth_core::append::Stderr;

let logger = LoggerBuilder::new()
    .dispatch(|d| d.append(Stderr::default()))
    .build();

let bridge = LogBridge::new(logger);
log::set_max_level(bridge.max_level());

log::info!(logger: bridge, "routed to an explicit Logger");
```

## Severity, target, and `log::kv` mapping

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
- **Structured `log::kv` pairs and `serde` feature**: Primitives (`null`, `bool`, integers, floats, `char`) and borrowed strings are forwarded without per-field heap allocations. Enable the optional `serde` Cargo feature (`log/kv_serde` + `logforth-core/serde`) to preserve nested maps, lists, byte buffers (such as `serde_bytes`), and enum variants captured with `:serde`; without `serde`, complex values (`:?`, `:%`, and `:err` when `log/kv_std` is enabled) format into strings via `Display`.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-bridge-log)
- [Logforth facade crate](https://docs.rs/logforth)

## License

Licensed under the Apache License, Version 2.0.
