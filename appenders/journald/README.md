# Logforth Journald Appender

`logforth-append-journald` provides [`Journald`](https://docs.rs/logforth-append-journald/0.8.0/logforth_append_journald/struct.Journald.html), an `Append` implementation for Unix systems that writes structured log entries directly to `systemd-journald` over its [native Unix datagram protocol](https://systemd.io/JOURNAL_NATIVE_PROTOCOL/) without linking `libsystemd`.

Most applications can enable this crate through the [`logforth`](https://crates.io/crates/logforth) facade crate with the `append-journald` feature (exposed on Unix targets under `logforth::append::journald`). Depend on `logforth-append-journald` directly when composing split `logforth-*` crates onto `logforth-core`.

## Quick start

```shell
cargo add logforth-core logforth-append-journald
```

```rust
use logforth_append_journald::Journald;
use logforth_core::LoggerBuilder;
use logforth_core::filter::LevelFilter;
use logforth_core::kv::Key;
use logforth_core::kv::Value;
use logforth_core::record::Level;
use logforth_core::record::Message;
use logforth_core::record::RecordBuilder;

fn main() -> Result<(), logforth_core::error::Error> {
    let journald = Journald::new()?
        .with_syslog_identifier("my-service")
        .with_extra_field("VERSION", env!("CARGO_PKG_VERSION"));

    let logger = LoggerBuilder::new()
        .filter(LevelFilter::MoreSevereEqual(Level::Info))
        .append(journald)
        .build();

    let attrs = [(Key::new("request_id"), Value::u64(42))];
    let record = RecordBuilder::now()
        .level(Level::Info)
        .attributes(&attrs)
        .message(Message::new("service started"))
        .build();
    logger.log(&record);
    Ok(())
}
```

Inspect structured fields with `journalctl -t my-service -o verbose` or `journalctl -t my-service -o json-pretty`.

## Field mapping and options

`Journald::append` encodes each `Record` directly into native journal fields without an intermediate text `Layout`:

| Journal field             | Source and behavior                                                                                                                        |
| :------------------------ | :----------------------------------------------------------------------------------------------------------------------------------------- |
| `PRIORITY`                | Decimal syslog priority `"0"`..=`"7"` mapped from `Record::level()` (see table below).                                                     |
| `MESSAGE`                 | Formatted `Record::message()` when present; multiline messages are preserved.                                                              |
| `SYSLOG_PID`              | Current process ID (`std::process::id()`).                                                                                                 |
| `SYSLOG_IDENTIFIER`       | Defaults to the current executable file name; override via `with_syslog_identifier(...)` or pass `""` to omit.                             |
| `CODE_FILE` / `CODE_LINE` | `Record::file()` and `Record::line()`, emitted when present.                                                                               |
| `CODE_MODULE`             | `Record::module_path()`, emitted when present.                                                                                             |
| `<STRUCTURED_KEY>`        | Sanitized `Record::attributes()`, active `Context` entries, and `with_extra_field` / `with_extra_fields` entries (`Bytes` stay binary).    |

| `Journald` method            | Effect                                                                                 |
| :--------------------------- | :------------------------------------------------------------------------------------- |
| `new()`                      | Opens `/run/systemd/journal/socket` and checks that it is reachable.                   |
| `from_socket_path(path)`     | Opens a custom Unix datagram socket path and checks that it is reachable.              |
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

`systemd-journald` restricts client field names to ASCII `A`..=`Z`, `0`..=`9`, and `_`, reserves leading `_` names for daemon-trusted fields (such as `_PID` and `_SYSTEMD_UNIT`), and caps names at 64 bytes. Structured and extra field keys are sanitized automatically: empty keys become `EMPTY`; ASCII lowercase letters are uppercased and disallowed characters become `_`; leading `_` or `0`..=`9` characters are prefixed with `ESCAPED_` (for example, `_pid` becomes `ESCAPED__PID` and `http.method` becomes `HTTP_METHOD`); and names are truncated to 64 bytes.

`Journald` reserves the seven metadata names in the field mapping above, even when a record omits a field. If an attribute, context key, or extra field matches one after sanitization, it gets the `ESCAPED_` prefix. For example, `message` becomes `ESCAPED_MESSAGE` and `code.file` becomes `ESCAPED_CODE_FILE`. The appender writes attributes, context, then extra fields and keeps all values when several keys produce the same custom name.

## Operational notes

- **Platform support**: `logforth-append-journald` exposes `Journald` on `cfg(unix)` targets and compiles as an empty crate on non-Unix targets (such as Windows) for cross-platform workspace builds.
- **Socket reachability and daemon restarts**: `Journald::new()` fails immediately if the socket is missing (for example, a container without the host journal socket). Logging continues across `systemd-journald` restarts.
- **Oversized entries**: On Linux, large entries are delivered automatically. On other Unix targets, entries over the datagram limit return an error.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-append-journald/0.8.0/logforth_append_journald/)
- [Logforth facade crate](https://docs.rs/logforth/0.34.0/logforth/)

## License

Licensed under the Apache License, Version 2.0.
