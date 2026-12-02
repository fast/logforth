# Logforth Journald Appender

`logforth-append-journald` provides [`Journald`](https://docs.rs/logforth-append-journald/0.5.0/logforth_append_journald/struct.Journald.html), a `logforth_core::Append` implementation for Unix systems that writes structured log entries directly to `systemd-journald` over its [native Unix datagram protocol](https://systemd.io/JOURNAL_NATIVE_PROTOCOL/) without linking `libsystemd`.

Most applications can enable this crate through the [`logforth`](https://crates.io/crates/logforth) facade crate with the `append-journald` feature (exposed on Unix targets as `logforth::append::Journald`). Depend on `logforth-append-journald` directly when composing split `logforth-*` crates onto `logforth-core`.

## Quick start

```shell
cargo add logforth-core logforth-append-journald
```

```rust,no_run
use logforth_append_journald::Journald;
use logforth_core::LoggerBuilder;
use logforth_core::record::Level;
use logforth_core::record::LevelFilter;

fn main() -> Result<(), logforth_core::Error> {
    let journald = Journald::new()?
        .with_syslog_identifier("my-service")
        .with_extra_field("VERSION", env!("CARGO_PKG_VERSION"));

    let logger = LoggerBuilder::new()
        .dispatch(|d| {
            d.filter(LevelFilter::MoreSevereEqual(Level::Info))
                .append(journald)
        })
        .build();

    logforth_core::info!(logger, ["request_id" = 42u64], "service started");
    Ok(())
}
```

Inspect structured fields with `journalctl -t my-service -o verbose` or `journalctl -t my-service -o json-pretty`.

## Field mapping and options

`Journald::append` encodes each `Record` directly into native journal fields without an intermediate text `Layout`:

| Journal field             | Source and behavior                                                                                                                               |
| :------------------------ | :------------------------------------------------------------------------------------------------------------------------------------------------ |
| `PRIORITY`                | Decimal syslog priority `"0"`..=`"7"` mapped from `Record::level()` (see table below).                                                            |
| `MESSAGE`                 | Formatted `Record::payload()`, length-prefixed so multiline messages are preserved intact.                                                        |
| `SYSLOG_PID`              | Current process ID (`std::process::id()`).                                                                                                        |
| `SYSLOG_IDENTIFIER`       | Defaults to the current executable file name; override via `with_syslog_identifier(...)` or pass `""` to omit.                                    |
| `CODE_FILE` / `CODE_LINE` | `Record::file()` and `Record::line()`, emitted when present.                                                                                      |
| `CODE_MODULE`             | `Record::module_path()`, emitted when present.                                                                                                    |
| `<STRUCTURED_KEY>`        | Sanitized `Record::key_values()`, non-colliding `Diagnostic` entries, and `with_extra_field` / `with_extra_fields` entries (`Bytes` stay binary). |

| `Journald` method            | Effect                                                                                 |
| :--------------------------- | :------------------------------------------------------------------------------------- |
| `new()`                      | Opens and probes `/run/systemd/journal/socket`.                                        |
| `from_socket_path(path)`     | Opens and probes a custom Unix datagram socket path.                                   |
| `with_syslog_identifier(id)` | Sets `SYSLOG_IDENTIFIER` (`""` omits it; default is the current executable file name). |
| `with_extra_field(k, v)`     | Appends a static custom journal field (`AsRef<str>`, `AsRef<[u8]>`) to every entry.    |
| `with_extra_fields(iter)`    | Appends multiple static custom journal fields to every entry.                          |

Logforth's 24 `Level` variants map to syslog/journal priority numbers following the OpenTelemetry severity mapping:

| `Level`                                                                      | `PRIORITY` | Syslog keyword |
| :--------------------------------------------------------------------------- | :--------- | :------------- |
| `Fatal`, `Fatal2`, `Fatal3`, `Fatal4`                                        | `0`        | `emerg`        |
| `Error3`, `Error4`                                                           | `1`        | `alert`        |
| `Error2`                                                                     | `2`        | `crit`         |
| `Error`                                                                      | `3`        | `err`          |
| `Warn`, `Warn2`, `Warn3`, `Warn4`                                            | `4`        | `warning`      |
| `Info2`, `Info3`, `Info4`                                                    | `5`        | `notice`       |
| `Info`                                                                       | `6`        | `info`         |
| `Debug`, `Debug2`, `Debug3`, `Debug4`, `Trace`, `Trace2`, `Trace3`, `Trace4` | `7`        | `debug`        |

`systemd-journald` restricts client field names to ASCII `A`..=`Z`, `0`..=`9`, and `_`, reserves leading `_` names for daemon-trusted fields (such as `_PID` and `_SYSTEMD_UNIT`), and caps names at 64 bytes. Structured and extra field keys are sanitized automatically: empty keys become `EMPTY`; ASCII lowercase letters are uppercased and disallowed characters become `_`; leading `_` or `0`..=`9` characters are prefixed with `ESCAPED_` (for example, `_pid` becomes `ESCAPED__PID` and `logforth.log_target` becomes `LOGFORTH_LOG_TARGET`); and names are truncated to 64 bytes.

## Operational notes

- **Platform support**: `logforth-append-journald` exposes `Journald` on `cfg(unix)` targets and compiles as an empty crate on non-Unix targets (such as Windows) for cross-platform workspace builds.
- **Fast-fail probe and daemon restarts**: `Journald::new()` probes `/run/systemd/journal/socket` (and `Journald::from_socket_path` probes a custom socket path) with an empty datagram at construction so missing container mounts fail immediately. Subsequent writes use unconnected `send_to` calls, surviving `systemd-journald` restarts transparently.
- **Oversized entries (`memfd` fallback)**: On Linux, entries exceeding the Unix datagram size limit (`EMSGSIZE`) are written to a fully sealed `memfd` and sent via `SCM_RIGHTS`. On non-Linux Unix targets, oversized datagrams return a `logforth_core::Error` routed to the configured `ErrorSink`.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-append-journald/0.5.0/logforth_append_journald/)
- [Logforth facade crate](https://docs.rs/logforth/0.31.0/logforth/)

## License

Licensed under the Apache License, Version 2.0.
