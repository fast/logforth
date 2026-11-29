# Logforth Syslog Appender

`logforth-append-syslog` provides [`Syslog`](https://docs.rs/logforth-append-syslog/latest/logforth_append_syslog/struct.Syslog.html) and [`SyslogBuilder`](https://docs.rs/logforth-append-syslog/latest/logforth_append_syslog/struct.SyslogBuilder.html), a `logforth_core::Append` implementation backed by [`fasyslog`](https://docs.rs/fasyslog/1.0.1/fasyslog/) that formats log records as [RFC 3164](https://datatracker.ietf.org/doc/html/rfc3164) (default) or [RFC 5424](https://datatracker.ietf.org/doc/html/rfc5424) syslog messages over UDP, TCP, TLS, and Unix domain sockets.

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

## Transports and framing

`SyslogBuilder` provides constructors across network and local transports:

| Constructor                                                                           | Transport, framing, and well-known target                                                                                     |
| :------------------------------------------------------------------------------------ | :---------------------------------------------------------------------------------------------------------------------------- |
| `udp_well_known()` / `udp(local, remote)`                                             | Unbuffered UDP datagrams (bound to `0.0.0.0:0` and sending to `127.0.0.1:514` per RFC 5426 §3.3 for `udp_well_known`).        |
| `broadcast_well_known()` / `broadcast(port)`                                          | Unbuffered UDP broadcast datagrams (bound to `0.0.0.0:0` and sending to `255.255.255.255:514` per RFC 5426 §3.3).             |
| `tcp_well_known()` / `tcp(addr)`                                                      | Buffered `\r\n`-framed TCP stream (connected to `127.0.0.1:601` per RFC 3195 §9.2 for `tcp_well_known`).                      |
| `rustls_well_known(domain)` / `rustls(addr, domain)` / `rustls_with(...)`             | Buffered `\r\n`-framed TLS stream (connected to `{domain}:6514` per RFC 5425 §4.1; requires the `rustls` Cargo feature).      |
| `native_tls_well_known(domain)` / `native_tls(addr, domain)` / `native_tls_with(...)` | Buffered `\r\n`-framed TLS stream (connected to `{domain}:6514` per RFC 5425 §4.1; requires the `native-tls` Cargo feature).  |
| `unix(path)` / `unix_datagram(path)` / `unix_stream(path)`                            | Unix domain socket (`cfg(unix)`; `unix(path)` probes datagram first and falls back to stream on `EPROTOTYPE`).                |
| `new(sender)`                                                                         | Wraps a preconfigured `fasyslog::sender::SyslogSender` (`fasyslog` is re-exported at the crate root).                         |

Datagram transports (`udp*`, `broadcast*`, `unix_datagram`) send one unbuffered packet per record. Stream transports (`tcp*`, `rustls*`, `native_tls*`, `unix_stream`) append `\r\n` after each message and buffer writes in user space; call `logger.flush()` before process exit when storing a `Logger` in a `static` (`Drop` also flushes pending writes).

## Message format and severity mapping

Each `Level` maps to one of the 8 syslog severities following the OpenTelemetry severity mapping:

| `Level`                            | Syslog severity | Code |
| :--------------------------------- | :-------------- | :--- |
| `Fatal..=Fatal4`                   | `EMERGENCY`     | 0    |
| `Error3`, `Error4`                 | `ALERT`         | 1    |
| `Error2`                           | `CRITICAL`      | 2    |
| `Error`                            | `ERROR`         | 3    |
| `Warn..=Warn4`                     | `WARNING`       | 4    |
| `Info2..=Info4`                    | `NOTICE`        | 5    |
| `Info`                             | `INFORMATIONAL` | 6    |
| `Debug..=Debug4`, `Trace..=Trace4` | `DEBUG`         | 7    |

Without `SyslogBuilder::layout`, the syslog `MSG` body contains only `Record::payload()`. Configure a `Layout` (such as logfmt or JSON) to serialize `Record::key_values()` and `Diagnostic` entries into `MSG`. In `SyslogFormat::RFC5424`, `MSGID` and `STRUCTURED-DATA` are emitted as `-`.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-append-syslog)
- [Logforth facade crate](https://docs.rs/logforth)

## License

Licensed under the Apache License, Version 2.0.
