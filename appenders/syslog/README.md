# Logforth Syslog Appender

`logforth-append-syslog` provides `Append` implementations backed by [`logforth-syslog`](https://crates.io/crates/logforth-syslog): [`SocketSyslog`](https://docs.rs/logforth-append-syslog/0.6.0/logforth_append_syslog/struct.SocketSyslog.html) for [RFC 3164](https://datatracker.ietf.org/doc/html/rfc3164) and [RFC 5424](https://datatracker.ietf.org/doc/html/rfc5424) messages over UDP, TCP, TCP+TLS ([RFC 5425](https://datatracker.ietf.org/doc/html/rfc5425)), and Unix domain sockets, and [`PosixSyslog`](https://docs.rs/logforth-append-syslog/0.6.0/logforth_append_syslog/struct.PosixSyslog.html) (`cfg(unix)`) for POSIX `<syslog.h>` (`syslog(3)`) via `libc`.

Most applications can enable this crate through the [`logforth`](https://crates.io/crates/logforth) facade crate with the `append-syslog` feature (exposed under `logforth::append::syslog`). Depend on `logforth-append-syslog` directly when composing split `logforth-*` crates onto `logforth-core`.

## Quick start

```shell
cargo add logforth-core logforth-append-syslog
```

```rust,no_run
use logforth_append_syslog::Facility;
use logforth_append_syslog::SocketSyslogBuilder;
use logforth_append_syslog::SyslogContext;
use logforth_core::LoggerBuilder;
use logforth_core::filter::LevelFilter;
use logforth_core::record::Level;

fn main() -> Result<(), logforth_core::error::Error> {
    let context = SyslogContext::from_system()
        .with_facility(Facility::Daemon)
        .with_app_name("my-service");

    let syslog = SocketSyslogBuilder::udp("127.0.0.1:514")?
        .context(context)
        .build();

    let logger = LoggerBuilder::new()
        .filter(LevelFilter::MoreSevereEqual(Level::Info))
        .append(syslog)
        .build();

    logforth_core::info!(logger, "service started");
    Ok(())
}
```

## Transports and options

`SocketSyslogBuilder` constructs `SocketSyslog` appenders across datagram and stream sockets:

| Constructor                                                    | Transport, default format, and framing                                                                                                                                     |
| :------------------------------------------------------------- | :------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `udp(remote)` / `udp_bind(local, remote)` / `udp_socket(sock)` | UDP datagrams (`Rfc5424`; `udp` auto-binds `0.0.0.0:0` or `[::]:0` to match `remote`).                                                                                     |
| `broadcast(port)`                                              | IPv4 broadcast UDP datagrams to `255.255.255.255:{port}` (`Rfc5424`).                                                                                                      |
| `tcp(addr)`                                                    | Reconnectable TCP stream (`Rfc5424`, `Framing::LineFeed`).                                                                                                                 |
| `tcp_tls(addr, handshake)`                                     | Reconnectable TCP+TLS stream wrapping each connected `TcpStream` via `handshake` (`Rfc5424`, `Framing::OctetCounting`).                                                    |
| `unix(path)` / `unix_datagram(path)` / `unix_stream(path)`     | Unix socket (`cfg(unix)`, `Rfc3164` in system local time, hostname omitted). `unix` tries datagram, then NUL-framed stream; `unix_stream` defaults to `Framing::LineFeed`. |

| `SocketSyslogBuilder` method | Effect                                                                                                                                                     |
| :--------------------------- | :--------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `format(fmt)`                | Selects `SyslogFormat::Rfc5424`, `SyslogFormat::rfc3164()` (system local time), or `SyslogFormat::Rfc3164(TimeZone)` (`logforth_append_syslog::jiff`).     |
| `context(ctx)`               | Sets the `SyslogContext` (`Facility`, hostname, app name, proc ID; defaults to `SyslogContext::from_system()`, except Unix RFC 3164 omits the hostname).   |
| `framing(framing)`           | Overrides stream `Framing` (`LineFeed`, `CarriageReturnLineFeed`, `Nul`, or `OctetCounting`).                                                              |
| `layout(layout)`             | Formats `MSG` with a `Layout` instead of emitting only `Record::payload()`.                                                                                |

`tcp_tls(addr, handshake)` resolves the address and connects and reconnects TCP for you; your `handshake` closure wraps each new `TcpStream` with the TLS library of your choice. It defaults to `SyslogFormat::Rfc5424` with `Framing::OctetCounting`.

With [`rustls`](https://docs.rs/rustls/0.23.42/rustls/):

```rust,ignore
use std::io;
use std::sync::Arc;
use std::time::Duration;

use logforth_append_syslog::SocketSyslog;
use logforth_append_syslog::SocketSyslogBuilder;
use rustls::ClientConfig;
use rustls::ClientConnection;
use rustls::StreamOwned;
use rustls::pki_types::ServerName;

fn build_rustls_syslog(tls_config: Arc<ClientConfig>) -> Result<SocketSyslog, logforth_core::error::Error> {
    let server_name = ServerName::try_from("logs.example.com")
        .map_err(|err| logforth_core::error::Error::new("invalid TLS server name").with_source(err))?
        .to_owned();

    let syslog = SocketSyslogBuilder::tcp_tls("logs.example.com:6514", move |mut tcp| {
        tcp.set_write_timeout(Some(Duration::from_secs(5)))?;
        let mut conn = ClientConnection::new(Arc::clone(&tls_config), server_name.clone())
            .map_err(io::Error::other)?;
        conn.complete_io(&mut tcp)?;
        Ok(StreamOwned::new(conn, tcp))
    })?
    .build();

    Ok(syslog)
}
```

With [`native-tls`](https://docs.rs/native-tls/0.2.18/native_tls/):

```rust,ignore
use std::io;

use logforth_append_syslog::SocketSyslog;
use logforth_append_syslog::SocketSyslogBuilder;
use native_tls::TlsConnector;

fn build_native_tls_syslog(connector: TlsConnector) -> Result<SocketSyslog, logforth_core::error::Error> {
    let syslog = SocketSyslogBuilder::tcp_tls("logs.example.com:6514", move |tcp| {
        connector
            .connect("logs.example.com", tcp)
            .map_err(io::Error::other)
    })?
    .build();

    Ok(syslog)
}
```

## Message format, POSIX syslog, and severity mapping

- **Syslog header**: `SocketSyslog` builds the RFC 3164 or RFC 5424 header from `Record::time()` and `SyslogContext` (in `SyslogFormat::Rfc5424`, `MSGID` is extracted from a string `"event_name"` key in `Record::key_values()` or `-` when unset, and `STRUCTURED-DATA` is `-`). `PosixSyslog` (`cfg(unix)`) lets `syslog(3)` add `<PRI>`, timestamp, ident, and pid, configured via `posix_openlog`. When wrapped in `Async`, `PosixSyslog`'s timestamp is the time of the `syslog(3)` call rather than `Record::time()`.
- **Payload-only default**: Without `SocketSyslogBuilder::layout` or `PosixSyslogBuilder::layout`, both `SocketSyslog` and `PosixSyslog` emit only `Record::payload()` as the message body (`MSG`); `Record::key_values()`, `Diagnostic` entries, and source location metadata (`module_path`, `file`, `line`, `column`) are omitted.
- **Configuring a `Layout`**: Attach `.layout(...)` when structured fields or source locations should be rendered into `MSG`, such as `JsonLayout::new()`, `LogfmtLayout::new()`, or `TextLayout::new().no_timestamp()`. Disabling `TextLayout`'s timestamp avoids duplicating the syslog header timestamp, while its uncolored default avoids writing terminal escape sequences to syslog.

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

## Documentation

- [Rust API documentation](https://docs.rs/logforth-append-syslog/0.6.0/logforth_append_syslog/)
- [`logforth-syslog`](https://docs.rs/logforth-syslog/0.2.0/logforth_syslog/)
- [Logforth facade crate](https://docs.rs/logforth/0.32.0/logforth/)

## License

Licensed under the Apache License, Version 2.0.
