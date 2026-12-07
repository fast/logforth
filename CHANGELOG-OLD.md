# Historical Changelog

## v0.31.0 (2026-12-03)

| Crate                                  | Version  |
| :------------------------------------- | :------- |
| `logforth`                             | `0.31.0` |
| `logforth-core`                        | `0.5.0`  |
| `logforth-logfmt`                      | `0.1.0`  |
| `logforth-syslog`                      | `0.1.0`  |
| `logforth-append-async`                | `0.5.0`  |
| `logforth-append-fastrace`             | `0.5.0`  |
| `logforth-append-file`                 | `0.5.0`  |
| `logforth-append-journald`             | `0.5.0`  |
| `logforth-append-opentelemetry`        | `0.5.0`  |
| `logforth-append-syslog`               | `0.5.0`  |
| `logforth-bridge-log`                  | `0.5.0`  |
| `logforth-diagnostic-fastrace`         | `0.5.0`  |
| `logforth-diagnostic-task-local`       | `0.5.0`  |
| `logforth-filter-rustlog`              | `0.5.0`  |
| `logforth-layout-google-cloud-logging` | `0.5.0`  |
| `logforth-layout-json`                 | `0.5.0`  |
| `logforth-layout-logfmt`               | `0.5.0`  |
| `logforth-layout-text`                 | `0.5.0`  |

### Breaking changes

* Raise the minimum supported Rust version (MSRV) from `1.89.0` to `1.91.0`.
* Upgrade `jiff` from `0.2` to `1.0` in `logforth-append-file`, `logforth-layout-json`, `logforth-layout-logfmt`, and `logforth-layout-text`.
* Remove `anyhow` from `logforth-core` and redesign `Error`: `Error::new` now accepts `impl Into<Cow<'static, str>>`, `Error::with_source` accepts `impl Into<Box<dyn std::error::Error + Send + Sync + 'static>>` and replaces any existing source instead of panicking, and `Error::{with_context, sources, from_io_error, from_fmt_error}` are removed; walk `.source()` for causal chains and construct descriptive `Error::new(...).with_source(...)` values at call sites.
* Replace `Trap`, `trap::BestEffortTrap`, `AsyncBuilder::trap`, and `FileBuilder::trap` with `ErrorSink` and `error::{StderrErrorSink, BlackHoleErrorSink}` across `logforth-core`, `logforth`, `logforth-append-async`, and `logforth-append-file`; configure runtime error handling via `LoggerBuilder::error_sink`, `AsyncBuilder::error_sink`, or `starter_log::LogStarter::error_sink`.
* Remove the `const APPEND: bool` generic parameter from `DispatchBuilder` in `logforth-core`; `DispatchBuilder::append` now returns `Self` in any order, and dispatches configured with no appenders are skipped when registered on `LoggerBuilder`.
* Replace `Filter::{enabled, matches}` and `FilterCriteria` in `logforth-core` with `Filter::{filter_level(&self, level: Level) -> FilterResult, filter(&self, record: &Record, diags: &dyn Diagnostic) -> FilterResult}`, precomputing level bitmasks across `Level::ALL` at `Logger` build time and changing `Logger::enabled` to accept `Level` instead of `&FilterCriteria`.
* Mark `record::LevelFilter` as `#[non_exhaustive]` in `logforth-core`; use `LevelFilter::test` or add a wildcard arm when matching.
* Replace `&[Box<dyn Diagnostic>]` with `&dyn Diagnostic` across `Filter::filter`, `Layout::format`, `Append::append`, and `MakeBody::create` in `logforth-core`, `logforth`, and peripheral crates, and relax the `'static` supertrait bound on `Diagnostic` to the `Box<dyn Diagnostic>` registration boundary; traverse diagnostics via `diags.visit(&mut visitor)` and pass `&()` for an empty context.
* Change `Layout::format` in `logforth-core` and built-in layouts to append formatted bytes into a caller-supplied `&mut Vec<u8>` and return `Result<(), Error>` instead of `Result<Vec<u8>, Error>`.
* Remove `Record::{target, target_static}` and `RecordBuilder::{target, target_static}` from `logforth-core`, updating `PlainTextLayout`, `TextLayout`, `JsonLayout` (now serializing `"module_path"`), and `LogfmtLayout` to read `Record::module_path`, stopping `OpentelemetryLog` from calling `LogRecord::set_target` (preserving the configured `InstrumentationScope` name), and omitting the non-standard `TARGET` field in `Journald`.
* Change `Record::filename` from `Cow<'a, str>` to `Option<&'a str>`, change `Record::key_values` from `&KeyValues<'a>` to `KeyValues<'a>` by value, and replace `Record::builder` with `RecordBuilder::new` in `logforth-core`; unwrap or match `Record::filename` when a fallback string is needed.
* Require `Sync` on `kv::Value::{debug, display}` in `logforth-core` so `Value<'a>` implements `Send + Sync` (local formatters over non-`Sync` values can construct `kv::DebugValue::new` and `kv::DisplayValue::new` directly), change `ValueOwned::bytes` to accept `impl Into<Box<[u8]>>`, replace `ValueOwned::{from_vec, from_hash_map}` with insertion-ordered `ValueOwned::{list, map}`, and resolve duplicate keys in `KeyValues::get` and `MapValue::get` using last-entry-wins order.
* Change `StaticDiagnostic` and `ThreadLocalDiagnostic` in `logforth-core` to store `(KeyOwned, ValueOwned)` instead of `(String, String)`: `StaticDiagnostic::new` now accepts `IntoIterator<Item = (K, V)>`, `StaticDiagnostic::insert` accepts `K: Into<KeyOwned>` and `V: Into<ValueOwned>`, and `ThreadLocalDiagnostic::{insert, remove}` are replaced by `ThreadLocalDiagnostic::scope` returning a `!Send` `ThreadLocalDiagnosticGuard`.
* Remove `Copy` from `ThreadLocalDiagnostic` in `logforth-core`, `TaskLocalDiagnostic` in `logforth-diagnostic-task-local`, and `FastraceDiagnostic` in `logforth-diagnostic-fastrace`.
* Reserve the `logforth.` key prefix in key-value pairs for Logforth (`"logforth.log_target"` carries explicit `log` target overrides from `LogBridge` into `RustLogFilter`).
* Promote `Logger`, `LoggerBuilder`, `DispatchBuilder`, and `builder` to the `logforth` crate root (removing `logforth::core`), remove `starter_log::builder` and `LogStarterBuilder`, unify `LogStarterTestingBuilder` and `LogStarterStdStreamBuilder` into `starter_log::LogStarter`, and replace `apply` / `try_apply` with `starter_log::LogStarterExt::{install, try_install}` (implemented for `Logger`, `LoggerBuilder`, `LogStarter`, and `LogBridge`).
* Replace `colored` with `anstyle` in `logforth-layout-text`: `TextLayout::{fatal_color, error_color, warn_color, info_color, debug_color, trace_color}` now accept `impl Into<anstyle::Color>` (re-exported via `logforth_layout_text::anstyle`), and `TextLayout` emits ANSI colors deterministically without per-record heap allocations unless `TextLayout::no_color` is set.
* Remove `{TextLayout, JsonLayout}::timestamp_format` in `logforth-layout-text` and `logforth-layout-json`; configure timestamps declaratively with `.timezone(tz)` (`+HH:MM`), `.utc()` (`Z`), `.precision(u8)` (default `6` for microseconds), or `TextLayout::no_timestamp()`, and implement `Layout` directly for custom timestamp formats.
* Rename `JsonLayout`'s structured record key-value and diagnostic sub-objects in `logforth-layout-json` from `"kvs"` and `"diags"` to `"attributes"` and `"context"`.
* Align `GoogleCloudLoggingLayout` in `logforth-layout-google-cloud-logging` with Google Cloud Structured Logging: map all 24 `Level` severities to canonical `LogSeverity` strings (`DEBUG`, `INFO`, `NOTICE`, `WARNING`, `ERROR`, `CRITICAL`, `ALERT`, and `EMERGENCY`), format `logging.googleapis.com/labels` values as JSON strings, omit `logging.googleapis.com/sourceLocation` when `file`, `line`, and `module_path` are all unset, and extract Cloud Trace correlation fields only from `Diagnostic` `("trace_id", "span_id", "sampled")` entries (removing the `"trace_sampled"` diagnostic alias and keeping `Record::key_values()` entries as ordinary payload or label fields).
* Replace `AsyncBuilder::buffered_lines_limit(Option<usize>)` with `AsyncBuilder::max_buffered_records(NonZeroUsize)` and change `AsyncBuilder::build` to return `Result<Async, Error>` in `logforth-append-async`, returning `Err` instead of panicking when `thread_name` contains NUL bytes or OS thread creation fails; pass a `NonZeroUsize` limit when bounding buffered records (omit `max_buffered_records` for unbounded buffering) and handle the `Result` from `build`.
* `File` in `logforth-append-file` now writes directly to target segment files instead of writing to an unnumbered active file and shifting reverse-numbered archives on rollover: unrotated output remains `<filename>[.<suffix>]`, time-only rotation writes `<filename>.<period>[.<suffix>]`, size rotation numbers segments in ascending order from `1` (oldest) as `<filename>[.<period>].<seq>[.<suffix>]`, `max_log_files` counts the active file toward the retention limit, and files from the previous naming scheme are ignored or ordered by ascending sequence number until moved or removed.
* `FileBuilder::rollover_size` in `logforth-append-file` now takes `NonZeroU64` instead of `NonZeroUsize` and rotates before a write would exceed the size limit rather than after, and `FileBuilder::build` now returns `Err` when `filename` is empty or when `filename` or `filename_suffix` is `.` or `..` or contains path separators or NUL bytes; update callers to pass `NonZeroU64` and valid filename components.
* Remove the redundant `"timestamp"` event property (and `jiff` dependency) from `FastraceEvent` in `logforth-append-fastrace` and require an active sampled `SpanContext::current_local_parent()` before recording events (skipping parentless `LocalCollector::start()` scopes); read event timestamps from `fastrace::collector::EventRecord::timestamp_unix_ns` instead.
* Broaden `Journald::with_syslog_identifier` in `logforth-append-journald` from `String` to `impl Into<String>`; pass string literals directly without `.into()` where type inference would otherwise be ambiguous.
* Upgrade `opentelemetry` and `opentelemetry_sdk` from `0.32.0` to `0.33.1` (re-exporting both crates), remove the mandatory `opentelemetry-otlp` dependency, and replace `OpentelemetryLogBuilder` (including `OpentelemetryLogBuilder::{label, labels}`) with `OpentelemetryLog::{new, with_make_body}` over `(InstrumentationScope, SdkLoggerProvider)` in `logforth-append-opentelemetry` so multiple channels can share a provider, custom `Resource` attributes, and custom `LogProcessor` pipelines without premature shutdown on `Drop`.
* `OpentelemetryLog` in `logforth-append-opentelemetry` now emits source location attributes under `code.module.name` (`Record::module_path`), `code.file.path`, `code.line.number`, and `code.column.number` instead of `module_path`, `file`, `line`, and `column`; update queries and processors matching the previous attribute names.
* Replace `fasyslog` with `logforth-syslog` in `logforth-append-syslog` and remove the `rustls` and `native-tls` Cargo features from `logforth-append-syslog` and `logforth`: `Syslog` and `SyslogBuilder` are renamed to `SocketSyslog` and `SocketSyslogBuilder` (re-exported as `logforth::append::SocketSyslog`), and `Facility`, `Severity`, `ParseError`, `SyslogContext`, `Framing`, and `jiff` are exported at the crate root.
* Mark `SyslogFormat` as `#[non_exhaustive]` in `logforth-append-syslog` and rename its variants `{RFC3164, RFC5424}` to `{Rfc3164, Rfc5424}`.
* Replace `{tcp_well_known, udp_well_known, broadcast_well_known, rustls*, native_tls*, new}` on `SocketSyslogBuilder` in `logforth-append-syslog` with fallible constructors returning `Result<SocketSyslogBuilder, logforth_core::Error>` (preserving `io::Error` via `.source()`), auto-binding `udp(remote)` (use `udp_bind` or `udp_socket` for explicit sockets), `tcp_tls(addr, handshake)` over caller-supplied TLS closures (defaulting to `Rfc5424` with RFC 5425 `Framing::OctetCounting`), and unbuffered `Framing::LineFeed` (`\n`) with lazy reconnection instead of buffered `\r\n` on stream transports.
* `RustLogFilterBuilder::{from_default_env, from_default_env_or, from_env, from_env_or, from_spec}` in `logforth-filter-rustlog` now return `Result<Self, Error>` and fail fast on malformed directives or non-UTF-8 environment variables instead of printing warnings to standard error, `RustLogFilterBuilder::{filter_level, filter_module}` are renamed to `{fallback, prefix}`, `RustLogFilterBuilder::try_from_spec` is removed, and `From<&str>` for `RustLogFilter` is replaced with `TryFrom<&str>`.
* `FutureExt::with_task_local_context` in `logforth-diagnostic-task-local` now accepts `IntoIterator<Item = (K, V)>` where `K: Into<KeyOwned>` and `V: Into<ValueOwned>` instead of `IntoIterator<Item = (String, String)>` and returns the named `TaskLocalFuture<Self>` wrapper, preserving typed values instead of converting them to strings and shadowing outer entries for the same key in nested scopes; pass keys and values directly without `.into()` where type inference would otherwise be ambiguous.
* `LogBridge::new` in `logforth-bridge-log` now accepts `Logger` by value instead of `impl Into<Arc<Logger>>` (pass `logger.clone()` when retaining another handle), and `Deref<Target = Logger>` is replaced with explicit `LogBridge::{logger, into_logger}` accessors so `Log::{enabled, log}` no longer collide with `Logger::{enabled, log}`.

### New features

* Add native structured logging macros (`log!`, `trace!`, `debug!`, `info!`, `warn!`, `error!`, and `fatal!`) in `logforth-core` and `logforth` supporting bracketed `"key" = value` fields on explicit `Logger` handles.
* Add `Level::ALL` and `RecordBuilder::time` in `logforth-core` to enumerate all 24 severities and construct records with an explicit observed timestamp.
* Add `ValueOwned::{from_serde, try_from_serde}` and `kv::ValueSerde` (`new`, `Deref`, and `LogValue`, behind the `serde` feature) in `logforth-core` to convert `serde::Serialize` values into `ValueOwned` snapshots without panicking or capture them as lazy structured fields.
* Add `kv::LogValue`, `Value::{owned, lazy_owned, to_owned}`, `Key::{as_str, to_owned}`, `KeyOwned::as_str`, `DebugValue::new`, `DisplayValue::new`, `KeyView::to_static_str`, and `ValueView::{is_none, to_bytes}` in `logforth-core`, and implement `From` on `kv::{KeyOwned, ValueOwned}` across scalars (including `NonZero*` integers), strings, byte slices, `Option<T>`, and borrowed `kv::{Key, KeyView, Value, ValueView}`.
* Add `ThreadLocalDiagnostic::scope` and `ThreadLocalDiagnosticGuard` in `logforth-core` for `!Send` RAII scoped thread-local diagnostics that restore shadowed entries on drop.
* Add `Error::message` and `LoggerBuilder::error_sink` in `logforth-core` (plus `starter_log::LogStarter::error_sink` in `logforth`) to inspect an error's own message and configure runtime error handling.
* Make `Logger` a pointer-sized `Clone` and `Default` handle over a shared pipeline, and add `const fn Logger::noop()`, `LoggerBuilder::new()` and `RecordBuilder::new()` (with `Default`), `const fn new()` on `PlainTextLayout`, `ThreadLocalDiagnostic`, `StderrErrorSink`, and `BlackHoleErrorSink`, and `new()` on `Stdout`, `Stderr`, and `Testing` in `logforth-core`.
* Implement `Append`, `ErrorSink`, `Filter`, and `Layout` in `logforth-core`, and `MakeBody` in `logforth-append-opentelemetry`, for `Arc<T>` and `&'static T` where `T: ?Sized`, and implement `Diagnostic` for `&T`, `Arc<T>`, `()`, `Option<T>`, slices, arrays, and `Vec` (including non-`'static` boxed trait objects).
* Add `starter_log::{LogStarterExt, LogStarter::try_build}` (with `Debug` for `LogStarter`), `layout::{json, logfmt}` module re-exports, and the `serde` feature (`logforth-core/serde`) in `logforth`.
* Add `const fn new()` on `GoogleCloudLoggingLayout`, `new()` on `TextLayout`, `LogfmtLayout`, and `JsonLayout`, `TextLayout::{no_timestamp, no_module_path, no_file}`, and `.utc()` / `.precision(u8)` across `TextLayout`, `LogfmtLayout`, and `JsonLayout` for zero-allocation RFC 3339 timestamp formatting.
* Emit `Record::column` across built-in layouts and omit unset location segments when `filename` or `module_path` is unset instead of formatting empty or `0` placeholders: `PlainTextLayout`, `TextLayout`, and `LogfmtLayout` format locations as `filename:line:column` (defaulting unset line or column numbers to `0` when `filename` is present), and `JsonLayout` emits `"column"` when set.
* Add `FileBuilder::timezone` and re-export `jiff` in `logforth-append-file` to configure the timezone used for rotation boundaries and segment filenames, defaulting to the system timezone.
* Add `Journald::{from_socket_path, socket_path}` in `logforth-append-journald`.
* Extract valid `Diagnostic` `("trace_id", "span_id")` pairs and optional boolean `"sampled"` flags into `LogRecord::set_trace_context` in `logforth-append-opentelemetry`.
* Add `PosixSyslog`, `PosixSyslogBuilder`, `{PosixSyslogOptions, posix_openlog, posix_closelog}` (`cfg(unix)`), and `SocketSyslogBuilder::{udp_socket, framing, timezone}` in `logforth-append-syslog` (re-exporting `PosixSyslog` as `logforth::append::PosixSyslog`).
* Add `const fn new()` on `FastraceEvent` in `logforth-append-fastrace`, `FastraceDiagnostic` in `logforth-diagnostic-fastrace`, and `TaskLocalDiagnostic` in `logforth-diagnostic-task-local`.
* Add `LogBridge::{max_level, logger, into_logger, try_install, install}`, `Clone`, `Default`, `From<Logger>`, and `pub extern crate log` in `logforth-bridge-log`, updating `log::set_max_level` automatically from enabled logger levels on installation.
* Add the standalone `#![no_std]` (`alloc`) `logforth-logfmt` crate providing a zero-dependency `logfmt` `Encoder` and zero-copy `Decoder`, and back `LogfmtLayout` in `logforth-layout-logfmt` with it.
* Add the standalone `logforth-syslog` crate providing RFC 3164 and RFC 5424 formatters (`SyslogContext`, `SdElement`, `SdParam`, `format_rfc3164`, `format_rfc5424`), datagram and reconnectable stream senders (`UdpSender`, `TcpSender`, `TcpTlsSender`, `UnixDatagramSender`, `UnixStreamSender`, `Sender`, `Framing`), and a Unix POSIX `<syslog.h>` backend (`posix::{LogOptions, openlog, syslog, closelog}`).

### Improvements

* Make `LevelFilter::test`, `Record` field accessors, and `Record::to_builder` `const fn`, return the closure result from `RecordOwned::with`, and implement `Hash` for `FilterResult` in `logforth-core`.
* Implement `Copy` for `kv::{Key, KeyView, Value, ValueView}`, `AsRef<str>` for `kv::{Key, KeyOwned, KeyView}`, `IntoIterator` for `kv::{KeyValues, ListValue, MapValue}`, `serde::Serialize` for `kv::{KeyValues, DebugValue, DisplayValue}` (behind `serde`), `Clone` and `Debug` for `kv::KeyValuesIter`, and `kv::Visitor` for `FnMut(KeyView, ValueView) -> Result<(), Error>` closures in `logforth-core`.
* Perform lossless checked range conversions across integer variants in `ValueView::{to_i64, to_u64, to_i128, to_u128}` in `logforth-core`.
* Write `kv::ValueView::Bytes` as raw binary field payloads in `logforth-append-journald`.
* Map `kv::ValueView::Bytes` to `AnyValue::Bytes` and omit empty default message bodies (leaving `SdkLogRecord::body` unset) in `logforth-append-opentelemetry`.
* Derive `PartialEq`, `Eq`, `Hash`, and `Default` (`Rfc3164`) for `SyslogFormat` in `logforth-append-syslog`.
* Implement `Clone` for `RustLogFilter` and `Clone` plus `const fn new()` for `RustLogFilterBuilder` in `logforth-filter-rustlog`, and normalize empty prefixes (`""` and `=level`) to the fallback rule.

### Performance improvements

* Avoid per-record intermediate value, string, and map allocations when formatting records in `JsonLayout`, `LogfmtLayout`, `GoogleCloudLoggingLayout`, `FastraceDiagnostic`, and `Journald` (preserving `Record::key_values` insertion order in `JsonLayout`).
* Avoid formatting message payloads and event properties in `FastraceEvent` when no sampled local parent span is active.
* Speed up level filtering in `RustLogFilter` by short-circuiting levels that are rejected or unconditionally accepted across all directives before prefix matching.

### Bug fixes

* `ValueView`'s `Display` implementation in `logforth-core` now formats list and map entries as values and string keys instead of internal wrapper representations.
* `Logger::log` and `Logger::flush` in `logforth-core` no longer panic when writing internal error reports to standard error fails.
* `PlainTextLayout` and `TextLayout` now omit the message separator space when the formatted payload is empty and return `Err` without modifying the output buffer instead of panicking when formatting fails.
* `TextLayout`, `LogfmtLayout`, `JsonLayout`, and `GoogleCloudLoggingLayout` now return `Err` instead of panicking on out-of-range record timestamps.
* `JsonLayout` and `GoogleCloudLoggingLayout` now serialize 128-bit integers outside 64-bit bounds as JSON numbers instead of degrading values or enclosing containers to strings.
* `LogfmtLayout` in `logforth-layout-logfmt` now escapes quoted strings with standard `\"`/`\\`/`\n`/`\r`/`\t`/`\u00XX` escapes instead of Rust debug escapes, encodes `ValueView::None` as `null` and literal `"null"` as `"\"null\""`, strips invalid characters from keys, and returns `Err` on empty keys.
* `GoogleCloudLoggingLayout` in `logforth-layout-google-cloud-logging` now gives explicit `Record` key-values precedence over colliding `Diagnostic` entries.
* `Async` in `logforth-append-async` now flushes inner appenders on `Drop` after draining queued records, isolates panics in inner appenders and `ErrorSink` during `append`, `flush`, and shutdown instead of terminating the worker thread or panicking in `Drop`, and waits for full bounded queues to drain during `flush` under `overflow_drop_incoming`.
* `File` in `logforth-append-file` now opens segment files in append mode so external truncation does not leave NUL holes, and no longer panics or truncates timestamps and file sizes on matching prefix/suffix edge cases, out-of-range timestamps, or 32-bit targets.
* `OpentelemetryLog` in `logforth-append-opentelemetry` now deduplicates top-level log attribute keys by default (giving explicit `Record` key-values precedence over `Diagnostic` entries and `Diagnostic` entries precedence over `code.*` source location attributes); call `OpentelemetryLog::allow_duplicate_keys` to forward repeated keys unmodified.
* `OpentelemetryLog` in `logforth-append-opentelemetry` now sets `LogRecord::set_timestamp` from `Record::time()` instead of overwriting the event timestamp with `SystemTime::now()`.
* `SocketSyslog` in `logforth-append-syslog` now formats syslog header timestamps from `Record::time()` instead of overwriting them with `SystemTime::now()`, and omits the RFC 3164 `HOSTNAME` token on local Unix socket builders (`SocketSyslogBuilder::{unix, unix_datagram, unix_stream}`) so `systemd-journald` and `rsyslog` parse `TAG[PID]` accurately.
* `ThreadLocalDiagnostic` and `TaskLocalDiagnostic` no longer panic when logging during thread-local teardown, degrading to an empty context instead.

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
