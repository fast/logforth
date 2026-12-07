# Logforth Syslog Appender

`logforth-append-syslog` provides two `logforth_core::Append` implementations backed by [`logforth-syslog`](https://crates.io/crates/logforth-syslog): [`SocketSyslog`](https://docs.rs/logforth-append-syslog/0.5.0/logforth_append_syslog/struct.SocketSyslog.html) for [RFC 3164](https://datatracker.ietf.org/doc/html/rfc3164) and [RFC 5424](https://datatracker.ietf.org/doc/html/rfc5424) messages over UDP, TCP, TCP+TLS ([RFC 5425](https://datatracker.ietf.org/doc/html/rfc5425)), and Unix domain sockets, and [`PosixSyslog`](https://docs.rs/logforth-append-syslog/0.5.0/logforth_append_syslog/struct.PosixSyslog.html) (`cfg(unix)`) for POSIX `<syslog.h>` (`syslog(3)`) via `libc`.

Most applications can enable this crate through the [`logforth`](https://crates.io/crates/logforth) facade crate with the `append-syslog` feature (exposed as `logforth::append::SocketSyslog`, `logforth::append::PosixSyslog` on Unix, and `logforth::append::syslog`). Depend on `logforth-append-syslog` directly when composing split `logforth-*` crates onto `logforth-core`.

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
    Ok(())
}
```

## Transports and options

`SocketSyslogBuilder` constructs `SocketSyslog` appenders across datagram and stream sockets:

| Constructor                                                    | Transport, default format, and framing                                                                                            |
| :------------------------------------------------------------- | :-------------------------------------------------------------------------------------------------------------------------------- |
| `udp(remote)` / `udp_bind(local, remote)` / `udp_socket(sock)` | Unbuffered UDP datagrams (`Rfc3164`; `udp` auto-binds `0.0.0.0:0` or `[::]:0` to match `remote`).                                 |
| `broadcast(port)`                                              | Unbuffered IPv4 broadcast UDP datagrams to `255.255.255.255:{port}` (`Rfc3164`).                                                  |
| `tcp(addr)`                                                    | Reconnectable TCP stream (`Rfc3164`, `Framing::LineFeed`).                                                                        |
| `tcp_tls(addr, handshake)`                                     | Reconnectable TCP+TLS stream wrapping each connected `TcpStream` via `handshake` (`Rfc5424`, `Framing::OctetCounting`).           |
| `unix(path)` / `unix_datagram(path)` / `unix_stream(path)`     | Unix domain socket (`cfg(unix)`, `Rfc3164` omits hostname by default; `unix` falls back from datagram to stream on `EPROTOTYPE`). |

| `SocketSyslogBuilder` method | Effect                                                                                                          |
| :--------------------------- | :-------------------------------------------------------------------------------------------------------------- |
| `format(fmt)`                | Selects `SyslogFormat::Rfc3164` or `SyslogFormat::Rfc5424`.                                                     |
| `context(ctx)`               | Sets the `SyslogContext` (`Facility`, hostname, app name, proc ID; defaults to `SyslogContext::from_system()`). |
| `framing(framing)`           | Overrides stream `Framing` (`LineFeed`, `CarriageReturnLineFeed`, `Nul`, or `OctetCounting`).                   |
| `timezone(tz)`               | Sets the `jiff::tz::TimeZone` for RFC 3164 header timestamps (re-exported at `logforth_append_syslog::jiff`).   |
| `layout(layout)`             | Formats `MSG` with a `Layout` instead of emitting only `Record::payload()`.                                     |

Every transport formats records outside the sender lock and sends each record immediately without hidden `BufWriter` buffering (`tcp_tls` also calls `Write::flush` on the wrapped TLS stream after every record), so logs are not stranded in user space during quiet intervals. To avoid coupling your dependency tree to a specific TLS implementation or crypto provider, `SocketSyslogBuilder::tcp_tls(addr, handshake)` manages DNS resolution, `TcpStream` connection, and lazy reconnection on disconnect, passing each newly connected `TcpStream` into your `handshake` closure (defaulting to RFC 5425 `SyslogFormat::Rfc5424` and `Framing::OctetCounting`).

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

fn build_rustls_syslog(tls_config: Arc<ClientConfig>) -> Result<SocketSyslog, logforth_core::Error> {
    let server_name = ServerName::try_from("logs.example.com")
        .map_err(|err| logforth_core::Error::new("invalid TLS server name").with_source(err))?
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

fn build_native_tls_syslog(connector: TlsConnector) -> Result<SocketSyslog, logforth_core::Error> {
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

- **Syslog header**: `SocketSyslog` formats the RFC 3164 or RFC 5424 header in Rust from `Record::time()` and `SyslogContext` (in `SyslogFormat::Rfc5424`, `MSGID` and `STRUCTURED-DATA` are emitted as `-`), whereas `PosixSyslog` (`cfg(unix)`, `PosixSyslog::new()` or `PosixSyslogBuilder::new()` with `.facility(...)` and `.layout(...)`) delegates header generation (`<PRI>`, OS call-time timestamp, `ident`, and `[pid]`) to `libc::syslog` using process-wide `posix_openlog` / `posix_closelog` state (`PosixSyslogOptions::PID`, etc.). Because `syslog(3)` stamps the OS clock at call time, buffered `Async` dispatch records the `syslog(3)` call time rather than preserving `Record::time()`.
- **Payload-only default**: Without `SocketSyslogBuilder::layout` or `PosixSyslogBuilder::layout`, both `SocketSyslog` and `PosixSyslog` emit only `Record::payload()` as the message body (`MSG`); `Record::key_values()`, `Diagnostic` entries, and source location metadata (`module_path`, `file`, `line`, `column`) are omitted.
- **Configuring a `Layout`**: Attach `.layout(...)` when structured fields or source locations should be rendered into `MSG`, such as `JsonLayout::new()`, `LogfmtLayout::new()`, or `TextLayout::new().no_timestamp().no_color()` (disabling `TextLayout`'s timestamp and ANSI color escapes avoids duplicating the syslog header timestamp or writing terminal escape sequences to syslog).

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

- [Rust API documentation](https://docs.rs/logforth-append-syslog/0.5.0/logforth_append_syslog/)
- [`logforth-syslog`](https://docs.rs/logforth-syslog/0.1.0/logforth_syslog/)
- [Logforth facade crate](https://docs.rs/logforth/0.31.0/logforth/)

## License

Licensed under the Apache License, Version 2.0.
