# Logforth Syslog Appender

`logforth-append-syslog` provides two `logforth_core::Append` implementations backed by [`logforth-syslog`](../../libs/syslog): [`SocketSyslog`](https://docs.rs/logforth-append-syslog/latest/logforth_append_syslog/struct.SocketSyslog.html) for [RFC 3164](https://datatracker.ietf.org/doc/html/rfc3164) and [RFC 5424](https://datatracker.ietf.org/doc/html/rfc5424) messages over UDP, TCP, TLS / custom streams, and Unix domain sockets, and [`PosixSyslog`](https://docs.rs/logforth-append-syslog/latest/logforth_append_syslog/struct.PosixSyslog.html) (`cfg(unix)`) for POSIX `<syslog.h>` (`syslog(3)`) via `libc`.

Most applications can enable this crate through the [`logforth`](../../logforth) facade crate with the `append-syslog` feature (exposed as `logforth::append::SocketSyslog`, `logforth::append::PosixSyslog` on Unix, and `logforth::append::syslog`). Depend on `logforth-append-syslog` directly when composing split `logforth-*` crates onto `logforth-core`.

## Quick start

```shell
cargo add logforth-core logforth-append-syslog
```

```rust,no_run
use logforth_append_syslog::Facility;
use logforth_append_syslog::SocketSyslogBuilder;
use logforth_append_syslog::SyslogContext;
use logforth_append_syslog::SyslogFormat;
use logforth_core::LoggerBuilder;
use logforth_core::record::Level;
use logforth_core::record::LevelFilter;

fn main() -> Result<(), logforth_core::Error> {
    let context = SyslogContext::from_system()
        .with_facility(Facility::Daemon)
        .with_app_name("my-service");

    let syslog = SocketSyslogBuilder::udp("127.0.0.1:514")?
        .format(SyslogFormat::Rfc5424)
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

## Socket transports, framing, and TLS

`SocketSyslogBuilder` constructs `SocketSyslog` appenders across datagram and stream transports:

| Constructor                                                   | Transport, default format, and framing                                                                                            |
| :------------------------------------------------------------ | :-------------------------------------------------------------------------------------------------------------------------------- |
| `udp(remote)` / `udp_bind(local, remote)` / `udp_socket(sock)`| Unbuffered UDP datagrams (`Rfc3164`; `udp` auto-binds `0.0.0.0:0` or `[::]:0` to match `remote`).                                 |
| `broadcast(port)`                                             | Unbuffered IPv4 broadcast UDP datagrams to `255.255.255.255:{port}` (`Rfc3164`).                                                  |
| `tcp(addr)`                                                   | Reconnectable TCP stream (`Rfc3164`, `Framing::LineFeed`).                                                                        |
| `tls(connector)`                                              | Reconnectable TLS stream over any `FnMut() -> io::Result<W>` (`Rfc5424`, `Framing::OctetCounting` per RFC 5425 §4.3).             |
| `stream(connector, framing)`                                  | Custom reconnectable stream transport (`Rfc3164`).                                                                                |
| `unix(path)` / `unix_datagram(path)` / `unix_stream(path)`    | Unix domain socket (`cfg(unix)`, `Rfc3164` omits hostname by default; `unix` falls back from datagram to stream on `EPROTOTYPE`). |

Every transport formats records outside the sender lock and sends each record immediately without hidden `BufWriter` buffering, so logs are not stranded in user space during quiet intervals. `jiff` is re-exported at the crate root (`logforth_append_syslog::jiff`) for configuring `SocketSyslogBuilder::timezone`.

## POSIX `<syslog.h>` (`cfg(unix)`)

On Unix targets, `PosixSyslog` (`PosixSyslog::new()` or `PosixSyslog::builder()`) dispatches records through `libc::syslog` without locking a user-space socket mutex. Call `posix::openlog` once at startup (and `posix::closelog` on shutdown if needed) when process-wide `openlog(3)` options such as `posix::LogOptions::PID` or an application identifier are desired.

## Message format and severity mapping

Each `Level` maps to one of the 8 syslog severities following the OpenTelemetry severity mapping:

| `Level`                            | Syslog severity | Code |
| :--------------------------------- | :-------------- | :--- |
| `Fatal..=Fatal4`                   | `Emergency`     | 0    |
| `Error3`, `Error4`                 | `Alert`         | 1    |
| `Error2`                           | `Critical`      | 2    |
| `Error`                            | `Error`         | 3    |
| `Warn..=Warn4`                     | `Warning`       | 4    |
| `Info2..=Info4`                    | `Notice`        | 5    |
| `Info`                             | `Informational` | 6    |
| `Debug..=Debug4`, `Trace..=Trace4` | `Debug`         | 7    |

Without `SocketSyslogBuilder::layout` (or `PosixSyslogBuilder::layout`), the message body contains only `Record::payload()`. Configure a `Layout` (such as logfmt or JSON) to serialize `Record::key_values()` and `Diagnostic` entries into `MSG`. `SocketSyslog` formats timestamps from `Record::time()` rather than `SystemTime::now()`.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-append-syslog)
- [`logforth-syslog`](../../libs/syslog)
- [`logforth` facade crate](../../logforth)

## License

Licensed under the Apache License, Version 2.0.
