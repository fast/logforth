# Historical Changelog

## v0.30.1 (2026-06-03)

### Improvements

* Reuse `'static` string keys in `logforth-bridge-log` via `log::kv::Key::to_static_str` when available.

## v0.30.0 (2026-06-03)

### Breaking changes

* Raise the minimum supported Rust version (MSRV) from `1.85.0` to `1.89.0`.
* Remove `Append::exit`; retain a `Logger` handle and call `Logger::flush()` during application shutdown.
* `Async::flush` now blocks until the worker thread drains and flushes all buffered records (routing downstream flush errors through the configured `Trap`).
* Change `Record::payload` from `&str` to `std::fmt::Arguments` and `RecordBuilder::payload` from `impl Into<Cow<'static, str>>` to `std::fmt::Arguments`.
* Remove `RecordOwned::as_record`; use `RecordOwned::with` to access a borrowed `Record` view.
* Rename `logforth_core::Error::set_source` to `Error::with_source` (panicking if a source is already set) and add `Error::sources`.
* Redesign `logforth_core::kv` to remove the `value-bag` dependency.
* Move `logforth_core::filter::env_filter` into the `logforth-filter-rustlog` crate and rename `EnvFilter` (along with its related types and feature flags) to `RustLogFilter`.

## v0.29.1 (2025-11-03)

### Bug fixes

* `Record::target_static` now returns `Option<&'static str>` instead of `Option<&str>`.

## v0.29.0 (2025-11-03)

### Breaking changes

* Rename `DefaultTrap` to `BestEffortTrap`.
* Rename `logforth_core::record::Metadata` to `FilterCriteria`.
* Redesign `LevelFilter` to support exact, negated, and directional severity comparisons.
* Align `Level` with OpenTelemetry severity numbers and add `Level::Fatal` variants.
* Rename `LogStarterStdStreamBuilder::with_layout` and `LogStarterStdStreamBuilder::with_filter` to `layout` and `filter`.

### New features

* Add `logforth-diagnostic-task-local` and `TaskLocalDiagnostic` for task-local key-value diagnostic context.

### Bug fixes

* `FastraceDiagnostic` now formats `trace_id` and `span_id` as hexadecimal strings.

## v0.28.1 (2025-10-06)

### Improvements

* Build docs.rs documentation with `doc_cfg` instead of `doc_auto_cfg`.

## v0.28.0 (2025-10-06)

### Breaking changes

* Split Logforth components into dedicated `logforth-*` crates behind feature flags on `logforth`, moving `TextLayout` behind `layout-text` (with color support always enabled when `layout-text` is active).
* Replace `anyhow::Result` across public interfaces with `Result<_, logforth::Error>`, and replace `log` crate record types (`log::Record`, `log::Metadata`, `log::Level`) on custom `Append`, `Layout`, `Filter`, and `Diagnostic` implementations with Logforth's own `Record`, `Metadata`, and `Level` types.
* Recommend configuring global `log` integration via `logforth::starter_log::builder().apply()` behind the `starter-log` feature flag.
* Replace built-in appender `NonBlocking` workers with the explicit `Async` wrapper appender.
* Remove `SingleFile` appender and rename `RollingFile` to `File` behind the `append-file` feature flag, requiring `filename` as a literal stem (renaming `filename_prefix` to `filename`), taking `NonZeroUsize` in `max_log_files`, disabling rollover by default, renaming `max_file_size` to `rollover_size`, replacing `rotation` with `rollover_minutely`, `rollover_hourly`, and `rollover_daily`, and numbering rolled archives sequentially (`<filename>[.<date>].1.<suffix>`, `<filename>[.<date>].2.<suffix>`, ...) instead of by timestamp alone.
* Move `EnvFilter` constructors (`from_env`, etc.) onto `EnvFilterBuilder` in the self-hosted directive parser.
* `JsonLayout` now collects diagnostic context into a separate `"diags"` field.
* Upgrade `opentelemetry` to `0.31.0`.

### Notable changes

* Format timestamps in `TextLayout`, `JsonLayout`, and `LogfmtLayout` as RFC 3339 (`+HH:MM`) instead of RFC 9557 (`+HH:MM[Zone]`).

### New features

* Add `PlainTextLayout` with zero external dependencies.
* Add `Async` appender for buffered background-thread logging with a configurable thread name and buffer limit.
* Add `Trap` and `DefaultTrap` for handling internal pipeline errors.

## v0.27.0 (2025-08-18)

### Notable changes

* Upgrade the workspace Rust edition to `2024` and declare supported target platforms.

## v0.26.2 (2025-07-13)

### Bug fixes

* `RollingFile` no longer fails to prune old log files on filesystems without `create_time` metadata.

## v0.26.1 (2025-06-05)

### New features

* Add `Testing` appender to emit records through `eprintln!` for test output capture.

## v0.26.0 (2025-06-04)

### Breaking changes

* Upgrade `opentelemetry` to `0.30.0`.
* Rename feature flags with component prefixes such as `append-rolling-file` and `layout-json`.
* `OpentelemetryLogBuilder::build` is now infallible, and `OpentelemetryLog` accepts `MakeBody` instead of `Layout`.
* `Filter::matches` and `Filter::enabled` now receive `&[Box<dyn Diagnostic>]` to inspect diagnostic context.

## v0.25.0 (2025-05-15)

### Breaking changes

* Raise the minimum supported Rust version (MSRV) to `1.85.0`.
* `OpentelemetryLogBuilder::new` now accepts `opentelemetry_otlp::LogExporter`.

### Improvements

* Export the `sampled` attribute in `FastraceDiagnostic`.

## v0.24.0 (2025-04-09)

### Breaking changes

* Convert `Diagnostic` into a trait with fallible `visit`, make `Visitor::visit` and `Append::flush` fallible, and remove public `NonBlocking` types and its feature flag.
* Rename `logforth::Builder` to `logforth::LoggerBuilder` and remove global `max_level` configuration from `LoggerBuilder`.
* Simplify `RollingFileBuilder` and `SyslogBuilder` construction by integrating `NonBlocking` management into the appenders (`RollingFileBuilder::new("logs")...build()` and `SyslogBuilder::tcp_well_known()?.build()`).

### New features

* Add `LogfmtLayout` for `logfmt` formatting.
* Add `GoogleStructuredLogLayout` for Google Cloud Structured Logging.
* Add `LoggerBuilder::build` to construct a `Logger` without installing it globally.

## v0.23.1 (2025-03-23)

### Improvements

* Upgrade `opentelemetry` to `0.29.0` to drop the transitive `axum` dependency.

## v0.23.0 (2025-03-17)

### Breaking changes

* Convert `Layout` and `Filter` into traits.
* Remove all default Cargo features, including `colored`.

### New features

* Add `StaticDiagnostic` for static key-value diagnostic context.

## v0.22.1 (2025-02-20)

### New features

* Expose `Layout::format` on `Layout` and built-in layout types, and expose `NonBlocking` methods publicly.

## v0.22.0 (2025-02-13)

### Breaking changes

* Upgrade `jiff` to `0.2.0` and `opentelemetry` to `0.28.0`.

## v0.21.0 (2025-01-15)

### Breaking changes

* Replace the `no-color` feature flag with `colored` and re-export `colored`.

## v0.20.0 (2025-01-08)

### Breaking changes

* Raise the minimum supported Rust version (MSRV) to `1.80.0` for `colored` `3.0`.
* Pass `diagnostics: &[Diagnostic]` to layouts and appenders, inspected via `logforth::diagnostic::Visitor`.

### New features

* Add `logforth::diagnostic::FastraceDiagnostic` for trace and span IDs and `logforth::diagnostic::ThreadLocalDiagnostic` for thread-local key-value context.

## v0.19.2 (2025-01-03)

### Bug fixes

* Require at least `env_filter` `0.1.1`.

## v0.19.1 (2024-12-20)

### Improvements

* Migrate from `log`'s `kv_unstable` feature to the stable `kv` feature.

## v0.19.0 (2024-12-07)

### Breaking changes

* Replace `module_path` with `target` in `JsonLayout` and `TextLayout`.
* Format internal logging errors using `Debug` instead of `Display`.

## v0.18.1 (2024-11-17)

### New features

* Re-export `broadcast` and `native_tls` constructors from `fasyslog`.

## v0.18.0 (2024-11-14)

### Breaking changes

* Map `log::Level::Info` to `syslog::Severity::Notice` and `log::Level::Debug` to `syslog::Severity::Info` (keeping `Error`, `Warn`, and `Trace` unchanged).

### New features

* Add the `journald` feature flag and appender.

## v0.17.1 (2024-11-12)

### Breaking changes

* Move the `syslog` re-export to `logforth::append::syslog::fasyslog`.

## v0.17.0 (2024-11-12)

### Breaking changes

* Rename the `rolling_file` feature flag to `rolling-file`.
* Parameterize `NonBlocking` over its appender type and move `NonBlocking` builders to `<appender>::non_blocking(...)`.

### New features

* Add the `syslog` feature flag and appender.

## v0.16.0 (2024-10-30)

### Breaking changes

* Make `JsonLayout`'s `tz` field private; configure it via `JsonLayout::timezone(tz)`.
* Require `DispatchBuilder` filters to be configured before appenders.

## v0.15.0 (2024-10-30)

### Breaking changes

* Simplify logger setup around `logforth::builder().dispatch(...).apply()` and add `logforth::stderr().apply()` and `logforth::stdout().apply()` presets respecting `RUST_LOG`.

## v0.14.0 (2024-10-28)

### Breaking changes

* Move layouts from `Dispatch` onto individual appenders (`append::Stdout::default().with_layout(...)`), and change the default layout of `Stdout`, `Stderr`, and `RollingFile` from `IdenticalLayout` to `TextLayout`.
* Remove `LevelFilter`, `TargetFilter`, and the `env-filter` feature flag in favor of always-enabled `EnvFilter`.
