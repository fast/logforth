# Logforth Syslog Appender

`logforth-append-syslog` provides [`Syslog`](https://docs.rs/logforth-append-syslog/latest/logforth_append_syslog/struct.Syslog.html) and [`SyslogBuilder`](https://docs.rs/logforth-append-syslog/latest/logforth_append_syslog/struct.SyslogBuilder.html), a `logforth_core::Append` implementation backed by [`fasyslog`](https://docs.rs/fasyslog) supporting RFC 3164 and RFC 5424 syslog messages over UDP, TCP, TLS, and Unix domain sockets.

Most applications can enable this crate through the [`logforth`](https://crates.io/crates/logforth) facade crate with the `append-syslog` feature (exposed as `logforth::append::Syslog` and `logforth::append::syslog`). Depend on `logforth-append-syslog` directly when composing split `logforth-*` crates onto `logforth-core`.

## Quick start

```shell
cargo add logforth-core logforth-append-syslog
```

```rust,no_run
use logforth_append_syslog::SyslogBuilder;
use logforth_append_syslog::SyslogFormat;
use logforth_append_syslog::fasyslog::Facility;
use logforth_append_syslog::fasyslog::format::SyslogContext;
use logforth_core::LoggerBuilder;
use logforth_core::record::Level;
use logforth_core::record::LevelFilter;

fn main() -> Result<(), logforth_core::Error> {
    let mut context = SyslogContext::default();
    context.facility(Facility::DAEMON).appname("my-service");

    let syslog = SyslogBuilder::udp_well_known()?
        .format(SyslogFormat::RFC5424)
        .context(context)
        .build();

    let logger = LoggerBuilder::new()
        .dispatch(|d| {
            d.filter(LevelFilter::MoreSevereEqual(Level::Info))
                .append(syslog)
        })
        .build();

    logforth_core::info!(logger, "service started");
    logger.flush();
    Ok(())
}
```

## Transports, formats, and severity mapping

`SyslogBuilder` provides constructors across network and local transports:

| Constructor                                                       | Transport and availability                                                                             |
| :---------------------------------------------------------------- | :----------------------------------------------------------------------------------------------------- |
| `udp_well_known()` / `udp(local, remote)`                         | Unbuffered UDP datagrams (`127.0.0.1:514` for `udp_well_known`).                                       |
| `broadcast_well_known()` / `broadcast(port)`                      | UDP broadcast packets (`255.255.255.255:514` for `broadcast_well_known`).                              |
| `tcp_well_known()` / `tcp(addr)`                                  | Buffered `\r\n`-framed TCP stream (`127.0.0.1:601` per RFC 3195 for `tcp_well_known`).                 |
| `rustls_well_known(domain)` / `rustls(addr, domain)` / `rustls_*` | Buffered `\r\n`-framed TLS stream (port `6514`; requires the `rustls` Cargo feature).                  |
| `native_tls_well_known(domain)` / `native_tls*`                   | Buffered `\r\n`-framed TLS stream (port `6514`; requires the `native-tls` Cargo feature).              |
| `unix(path)` / `unix_datagram(path)` / `unix_stream(path)`        | Unix domain datagram or stream socket (`cfg(unix)`; `unix(path)` selects datagram or stream).          |
| `new(sender)`                                                     | Wraps any preconfigured `fasyslog::sender::SyslogSender` (`fasyslog` is re-exported at crate root).    |

Logforth's 24 `Level` variants map to the 8 syslog severities following the OpenTelemetry severity mapping:

| `Level`                                                                      | Syslog severity | Code |
| :--------------------------------------------------------------------------- | :-------------- | :--- |
| `Fatal`, `Fatal2`, `Fatal3`, `Fatal4`                                        | `EMERGENCY`     | `0`  |
| `Error3`, `Error4`                                                           | `ALERT`         | `1`  |
| `Error2`                                                                     | `CRITICAL`      | `2`  |
| `Error`                                                                      | `ERROR`         | `3`  |
| `Warn`, `Warn2`, `Warn3`, `Warn4`                                            | `WARNING`       | `4`  |
| `Info2`, `Info3`, `Info4`                                                    | `NOTICE`        | `5`  |
| `Info`                                                                       | `INFORMATIONAL` | `6`  |
| `Debug`, `Debug2`, `Debug3`, `Debug4`, `Trace`, `Trace2`, `Trace3`, `Trace4` | `DEBUG`         | `7`  |

## Operational notes

- **Structured key-values and layouts**: Without `.layout(...)`, the syslog `MSG` body contains only the formatted `Record::payload()` (and RFC 5424 `MSGID` and `STRUCTURED-DATA` are `-`). Configure `.layout(...)` (for example, `LogfmtLayout` or `JsonLayout`) when `Record::key_values()` and `Diagnostic` entries should be serialized into `MSG`.
- **Stream buffering and flush**: Datagram transports (`udp*`, `unix_datagram`) emit one packet per `append` call. Stream transports (`tcp*`, `unix_stream`, `rustls*`, `native_tls*`) buffer writes in user space; call `logger.flush()` before process exit when storing a `Logger` in a `static` (`Drop` also flushes when the appender is dropped).

## Documentation

- [Rust API documentation](https://docs.rs/logforth-append-syslog)
- [Logforth facade crate](https://docs.rs/logforth)

## License

Licensed under the Apache License, Version 2.0.
