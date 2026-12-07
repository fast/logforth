# Logforth File Appender

`logforth-append-file` provides [`File`](https://docs.rs/logforth-append-file/0.5.0/logforth_append_file/struct.File.html) and [`FileBuilder`](https://docs.rs/logforth-append-file/0.5.0/logforth_append_file/struct.FileBuilder.html), a `logforth_core::Append` implementation for writing log records to a single append-mode file or direct-write time- and size-rotated segment files.

Most applications can enable this crate through the [`logforth`](https://crates.io/crates/logforth) facade crate with the `append-file` feature (exposed as `logforth::append::File`, `logforth::append::file::FileBuilder`, and the re-exported `logforth::append::file::jiff`). Depend on `logforth-append-file` directly when composing split `logforth-*` crates onto `logforth-core`.

## Quick start

```shell
cargo add logforth-core logforth-append-file logforth-layout-json
```

```rust
use std::num::NonZeroU64;
use std::num::NonZeroUsize;

use logforth_append_file::FileBuilder;
use logforth_append_file::jiff::tz::TimeZone;
use logforth_core::LoggerBuilder;
use logforth_core::record::LevelFilter;
use logforth_layout_json::JsonLayout;

fn main() -> Result<(), logforth_core::Error> {
    let file = FileBuilder::new("logs", "my_app")
        .filename_suffix("log")
        .layout(JsonLayout::new())
        .rollover_daily()
        .timezone(TimeZone::UTC)
        .rollover_size(NonZeroU64::new(64 * 1024 * 1024).unwrap())
        .max_log_files(NonZeroUsize::new(14).unwrap())
        .build()?;

    let logger = LoggerBuilder::new()
        .dispatch(|d| d.filter(LevelFilter::All).append(file))
        .build();

    logforth_core::info!(logger, ["port" = 8080], "server listening");
    Ok(())
}
```

To decouple caller threads from disk writes and rollover directory scans, wrap `File` inside [`logforth-append-async`](https://crates.io/crates/logforth-append-async):

```rust
use std::num::NonZeroUsize;

use logforth_append_async::AsyncBuilder;
use logforth_append_file::FileBuilder;
use logforth_core::LoggerBuilder;

fn main() -> Result<(), logforth_core::Error> {
    let file = FileBuilder::new("logs", "my_app")
        .filename_suffix("log")
        .rollover_daily()
        .build()?;

    let (async_file, _guard) = AsyncBuilder::new("logforth-file")
        .max_buffered_records(NonZeroUsize::new(4096).unwrap())
        .append(file)
        .build()?;

    let logger = LoggerBuilder::new()
        .dispatch(|d| d.append(async_file))
        .build();
    logforth_core::info!(logger, "queued on background worker");
    Ok(())
}
```

## Segment naming and options

Given `FileBuilder::new(dir, "my_app").filename_suffix("log")`, segment filenames depend on the configured rotation policy:

| Policy          | Example filename              |
| :-------------- | :---------------------------- |
| No rotation     | `my_app.log`                  |
| Minutely        | `my_app.2026-11-29-17-05.log` |
| Hourly          | `my_app.2026-11-29-17.log`    |
| Daily           | `my_app.2026-11-29.log`       |
| Size            | `my_app.1.log`                |
| Hourly and size | `my_app.2026-11-29-17.1.log`  |

| `FileBuilder` method     | Effect                                                                                                                                      |
| :----------------------- | :------------------------------------------------------------------------------------------------------------------------------------------ |
| `new(basedir, filename)` | Sets the target directory (created and anchored to an absolute path on `build`) and literal filename stem; rotation is disabled by default. |
| `filename_suffix(ext)`   | Appends `.ext` after any period and sequence fields (stripping at most one leading `.`); passing `""` clears a previously set suffix.       |
| `layout(layout)`         | Sets the `Layout` used to format each record before appending `\n` (default: `PlainTextLayout`).                                            |
| `rollover_minutely()`    | Rotates at the start of every minute (`YYYY-MM-DD-HH-MM`) in the configured `timezone`.                                                     |
| `rollover_hourly()`      | Rotates at the start of every hour (`YYYY-MM-DD-HH`) in the configured `timezone`.                                                          |
| `rollover_daily()`       | Rotates at calendar midnight (`YYYY-MM-DD`, `00:00`) in the configured `timezone`.                                                          |
| `timezone(tz)`           | Sets the `jiff::tz::TimeZone` used for period boundaries and filenames (default: `TimeZone::system()`).                                     |
| `rollover_size(bytes)`   | Rotates before a record (including `\n`) would exceed `bytes` (`NonZeroU64`), numbering segments `.1`, `.2`, ... within each period.        |
| `max_log_files(count)`   | Retains at most `count` (`NonZeroUsize`) matching regular files across all periods, including the active segment.                           |

## Migrating from other file appenders

`logforth-append-file` uses **direct-write rotation** (modeled after Apache Log4j 2's [`DirectWriteRolloverStrategy`](https://logging.apache.org/log4j/2.x/manual/appenders/rolling-file.html) and Rust's [`tracing-appender`](https://docs.rs/tracing-appender/0.2.4/tracing_appender/)) rather than writing to a fixed active filename and renaming archives on rollover. If you are coming from Logback, Log4j 2, Go's [`lumberjack`](https://github.com/natefinch/lumberjack), or Python's `logging.handlers`, note the behavioral differences below:

| Behavior                | `logforth-append-file`                                | Logback (`SizeAndTimeBasedRollingPolicy`)    | Log4j 2 (`RollingFileAppender`)                        | Go `lumberjack` / Python `logging.handlers`                | Rust `tracing-appender`            |
| :---------------------- | :---------------------------------------------------- | :------------------------------------------- | :----------------------------------------------------- | :--------------------------------------------------------- | :--------------------------------- |
| Rollover model          | Direct write; segment files are never renamed         | Rename if `file` is set; direct if unset     | Rename (`Default`) or direct (`DirectWrite`)           | Rename active file on rollover                             | Direct write; never renamed        |
| Sequence order          | `.1` is oldest, higher is newer (starts at `1`)       | `%i` starts at `0` (`0` is oldest)           | `DirectWrite` starts at `1` (oldest); `Default` varies | Python `.1` is newest (shifted up); `lumberjack` uses time | Time-based only (no size sequence) |
| Extension placement     | `filename` + `.period` + `.seq` + `.filename_suffix`  | Pattern string (`app.%d.%i.log`)             | Pattern string (`app-%d-%i.log`)                       | `lumberjack`: `app-<ts>.log`; Python: `app.log.1`          | `prefix` + `.period` + `.suffix`   |
| Oversized single record | Written whole to an empty segment without error       | Written whole (exceeds `maxFileSize`)        | Written whole                                          | `lumberjack` returns an error; Python exceeds `maxBytes`   | N/A (no size limit)                |
| Retention count         | Global matching files **including** the active file   | `maxHistory` counts periods + `totalSizeCap` | `DirectWrite`: `maxFiles`; `Default`: `max`            | `MaxBackups` / `backupCount` exclude the active file       | Matching prefix/suffix files       |
| Default timezone        | `TimeZone::system()` (configurable via `.timezone()`) | System timezone (configurable in `%d`)       | System timezone (configurable in `%d`)                 | UTC (`lumberjack`) / local (`TimedRotatingFileHandler`)    | UTC only                           |

Practical tips when adopting `logforth-append-file`:

- **Point log shippers and tail commands at globs**: When time or size rotation is enabled, there is no constant `my_app.log` base file being renamed at rollover. Configure Vector, Fluent Bit, Filebeat, or Grafana Alloy to watch `my_app.*.log`. Because `.1` is the oldest segment in a period and higher sequence numbers are newer, inspect the latest segment via `ls -t logs/my_app.*.log | head -n 1` rather than assuming `.1` is newest.
- **Pass extensions through `filename_suffix`**: `filename` is treated as a literal stem. Calling `FileBuilder::new("logs", "my_app.log")` produces `my_app.log.2026-11-29`, whereas `FileBuilder::new("logs", "my_app").filename_suffix("log")` places period and sequence fields before `.log` (`my_app.2026-11-29.log`).
- **Include the active segment in `max_log_files`**: `max_log_files(NonZeroUsize::new(7).unwrap())` retains 1 active file plus up to 6 historical segments (equivalent to `backupCount=6` in Python or `MaxBackups: 6` in `lumberjack`). Only regular files matching the exact configured grammar are counted or pruned; unrelated files, directories, and symlinks in `basedir` are untouched.

## Limitations and when to choose another appender

In-process file rotation is convenient for standalone binaries, CLI tools, desktop apps, and bare-metal services without a log collector, but carries inherent operational tradeoffs:

- **Synchronous disk syscalls on caller threads**: `File::append` formats each record outside its writer lock, then acquires a `Mutex` and performs an unbuffered `O_APPEND` write syscall (plus `read_dir` and `unlink` on rollover). Unbuffered writes ensure committed records survive an application crash or `abort()` without losing a user-space `BufWriter` tail, though `File` does not call `fsync` against OS power loss. For latency-sensitive servers or async runtimes (such as Tokio), wrap `File` in [`logforth-append-async`](https://crates.io/crates/logforth-append-async) so disk I/O and rollover cleanup run on a background worker thread.
- **Single-writer ownership per file pattern**: `File` tracks active segment byte counts in memory and enforces `max_log_files` without cross-process file locks (`flock`). Share a single `Logger` (or `Arc<File>`) across threads within a process, and assign separate directories (or non-overlapping segment patterns) to distinct writer instances or processes; overlapping `File` writers will miscount segment sizes and can prune one another's active segment.
- **No built-in compression or `SIGHUP` reopen**: `File` does not run gzip/zstd compression in-process. Once a rotation period has elapsed (assuming the system clock does not step backward into that period), external jobs can compress completed segments, though renaming `*.log` to `*.log.gz` excludes them from `max_log_files` tracking. In unrotated single-file mode, `File` keeps its open file descriptor indefinitely; if you rely on external `logrotate`, either use `copytruncate` or switch to `FileBuilder`'s built-in rotation.
- **Containers, serverless, and managed hosts**: Writing rotating files inside Docker, Kubernetes, Cloud Run, or serverless sandboxes stores logs on ephemeral overlay disks where crashes or pod evictions discard unshipped segments and risk local disk pressure. Prefer platform-native Logforth appenders in those environments:
  - **Container runtimes and cloud platforms (Docker, Kubernetes, Cloud Run, ECS)**: Write to [`Stdout`](https://docs.rs/logforth-core/0.5.0/logforth_core/append/struct.Stdout.html) or [`Stderr`](https://docs.rs/logforth-core/0.5.0/logforth_core/append/struct.Stderr.html) with [`logforth-layout-json`](https://crates.io/crates/logforth-layout-json) or [`logforth-layout-google-cloud-logging`](https://crates.io/crates/logforth-layout-google-cloud-logging) so the platform runtime handles log capture, rotation, and shipping.
  - **Linux `systemd` services**: Use [`logforth-append-journald`](https://crates.io/crates/logforth-append-journald) (or `Stderr` under a unit) to preserve structured fields, severity levels, and journald retention policies.
  - **Syslog daemons (`rsyslog`, `syslog-ng`)**: Use [`logforth-append-syslog`](https://crates.io/crates/logforth-append-syslog) to forward RFC 3164 or RFC 5424 records over UDP, TCP, TLS, or Unix domain sockets.
  - **OpenTelemetry pipelines**: Use [`logforth-append-opentelemetry`](https://crates.io/crates/logforth-append-opentelemetry) to batch and export structured `LogRecord` telemetry over OTLP gRPC or HTTP.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-append-file/0.5.0/logforth_append_file/)
- [Logforth facade crate](https://docs.rs/logforth/0.31.0/logforth/)

## License

Licensed under the Apache License, Version 2.0.
