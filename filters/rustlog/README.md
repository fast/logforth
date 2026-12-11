# Logforth `RUST_LOG` Filter

`logforth-filter-rustlog` provides [`RustLogFilter`](https://docs.rs/logforth-filter-rustlog/0.6.0/logforth_filter_rustlog/struct.RustLogFilter.html) and [`RustLogFilterBuilder`](https://docs.rs/logforth-filter-rustlog/0.6.0/logforth_filter_rustlog/struct.RustLogFilterBuilder.html), implementing `Filter` with `RUST_LOG`-style prefix and fallback directives.

Most applications can enable this crate through the [`logforth`](https://crates.io/crates/logforth) facade crate with the `filter-rustlog` feature (included in `starter-log`). Depend on `logforth-filter-rustlog` directly when composing split `logforth-*` crates onto `logforth-core`.

## Quick start

```shell
cargo add logforth-core logforth-filter-rustlog
```

```rust
use logforth_core::LoggerBuilder;
use logforth_core::append::Stderr;
use logforth_core::filter::LevelFilter;
use logforth_core::record::Level;
use logforth_filter_rustlog::RustLogFilterBuilder;

fn build_logger() -> Result<logforth_core::Logger, logforth_core::error::Error> {
    let builder = RustLogFilterBuilder::from_default_env_or("info,my_app::db=debug")?;
    let filter = builder
        .prefix("hyper", LevelFilter::MoreSevereEqual(Level::Warn))
        .build();

    Ok(LoggerBuilder::new()
        .filter(filter)
        .append(Stderr::new())
        .build())
}
```

## Configuration and directive syntax

`RustLogFilterBuilder` parses directive strings from environment variables or explicit specifications and allows programmatic overrides:

| `RustLogFilterBuilder` method  | Effect                                                                                      |
| :----------------------------- | :------------------------------------------------------------------------------------------ |
| `new()`                        | Creates an empty builder (defaults unmatched fallback to `Error` if nothing is configured). |
| `from_default_env()`           | Parses `RUST_LOG` when set; returns an empty builder when unset.                            |
| `from_default_env_or(default)` | Parses `RUST_LOG` when set, or `default` when unset.                                        |
| `from_env(name)`               | Parses environment variable `name` when set; returns an empty builder when unset.           |
| `from_env_or(name, default)`   | Parses environment variable `name` when set, or `default` when unset.                       |
| `from_spec(spec)`              | Parses a comma-separated directive string directly.                                         |
| `fallback(filter)`             | Sets the unmatched fallback `LevelFilter`.                                                  |
| `prefix(prefix, filter)`       | Sets the `LevelFilter` for a target prefix (`""` sets the fallback).                        |
| `build()`                      | Builds the `RustLogFilter` (prefix-only builders default unmatched targets to `Off`).       |

Specifications consist of comma-separated directives evaluated case-insensitively across all 24 Logforth severity levels plus the pseudo-levels `off` and `all`. Valid level names are `trace` through `trace4`, `debug` through `debug4`, `info` through `info4`, `warn` through `warn4`, `error` through `error4`, and `fatal` through `fatal4`:

| Directive       | Meaning                                                                             |
| :-------------- | :---------------------------------------------------------------------------------- |
| `off`           | Disables all levels as the unmatched fallback.                                      |
| `all`           | Enables all levels as the unmatched fallback.                                       |
| `info`          | Enables `info` and more severe levels as the unmatched fallback.                    |
| `my_crate`      | Enables all levels (`all`) for targets starting with `my_crate`.                    |
| `my_crate=warn` | Enables `warn` and more severe levels for targets starting with `my_crate`.         |
| `my_crate=off`  | Disables all levels for targets starting with `my_crate`.                           |
| `=`             | Equivalent to `all` (enables all levels as the unmatched fallback).                 |
| `=info`         | Equivalent to `info` (enables `info` and more severe levels as the fallback).       |
| `my_crate=`     | Equivalent to `my_crate` (enables all levels for targets starting with `my_crate`). |

- **Longest prefix wins**: When multiple prefix directives match a record, the longest matching prefix determines the threshold.
- **Target resolution**: Prefix directives match an explicit `"log.target"` string entry in `Record::metadata()` when present (for example, custom targets forwarded by `logforth-bridge-log`), falling back to `Record::module_path`. Application `Record::key_values()` never override target routing.
- **Fail-fast validation**: Malformed directives and non-UTF-8 environment variables return `Error` immediately instead of printing warnings to standard error.

## Acknowledgments

Directive syntax and prefix matching are adapted from [`env_filter`](https://crates.io/crates/env_filter), tailored to Logforth's 24-level model, `FilterResult` pipeline, and structured target overrides without regex payload filtering.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-filter-rustlog/0.6.0/logforth_filter_rustlog/)
- [Logforth facade crate](https://docs.rs/logforth/0.32.0/logforth/)

## License

Licensed under the Apache License, Version 2.0.
