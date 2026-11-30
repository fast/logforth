# Logforth Syslog Appender

`logforth-append-syslog` provides two `logforth_core::Append` implementations backed by [`logforth-syslog`](https://crates.io/crates/logforth-syslog): [`SocketSyslog`](https://docs.rs/logforth-append-syslog/0.4.0/logforth_append_syslog/struct.SocketSyslog.html) for [RFC 3164](https://datatracker.ietf.org/doc/html/rfc3164) and [RFC 5424](https://datatracker.ietf.org/doc/html/rfc5424) messages over UDP, TCP, TCP+TLS ([RFC 5425](https://datatracker.ietf.org/doc/html/rfc5425)), and Unix domain sockets, and [`PosixSyslog`](https://docs.rs/logforth-append-syslog/0.4.0/logforth_append_syslog/struct.PosixSyslog.html) (`cfg(unix)`) for POSIX `<syslog.h>` (`syslog(3)`) via `libc`.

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
    logger.flush();
    Ok(())
}
```

## Socket transports and framing

`SocketSyslogBuilder` constructs `SocketSyslog` appenders across datagram and stream sockets:

| Constructor                                                    | Transport, default format, and framing                                                                                            |
| :------------------------------------------------------------- | :-------------------------------------------------------------------------------------------------------------------------------- |
| `udp(remote)` / `udp_bind(local, remote)` / `udp_socket(sock)` | Unbuffered UDP datagrams (`Rfc3164`; `udp` auto-binds `0.0.0.0:0` or `[::]:0` to match `remote`).                                 |
| `broadcast(port)`                                              | Unbuffered IPv4 broadcast UDP datagrams to `255.255.255.255:{port}` (`Rfc3164`).                                                  |
| `tcp(addr)`                                                    | Reconnectable TCP stream (`Rfc3164`, `Framing::LineFeed`).                                                                        |
| `tcp_tls(addr, handshake)`                                     | Reconnectable TCP+TLS stream wrapping each connected `TcpStream` via `handshake` (`Rfc5424`, `Framing::OctetCounting`).           |
| `unix(path)` / `unix_datagram(path)` / `unix_stream(path)`     | Unix domain socket (`cfg(unix)`, `Rfc3164` omits hostname by default; `unix` falls back from datagram to stream on `EPROTOTYPE`). |

Every transport formats records outside the sender lock and sends each record immediately without hidden `BufWriter` buffering, so logs are not stranded in user space during quiet intervals. `jiff` is re-exported at the crate root (`logforth_append_syslog::jiff`) for configuring `SocketSyslogBuilder::timezone`.

### TLS integration (`rustls` and `native-tls`)

To avoid coupling your dependency tree to a specific TLS implementation or crypto provider, `SocketSyslogBuilder::tcp_tls(addr, handshake)` manages DNS resolution, `TcpStream` connection, and lazy reconnection on disconnect, passing each newly connected `TcpStream` into your `handshake` closure to establish TLS (defaulting to RFC 5425 `SyslogFormat::Rfc5424` and `Framing::OctetCounting`).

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

## POSIX `<syslog.h>` (`cfg(unix)`)

On Unix targets, `PosixSyslog` (`PosixSyslog::new()` or `PosixSyslog::builder()`) dispatches records through `libc::syslog` without locking a user-space socket mutex. Unlike `SocketSyslog`, which renders the RFC 3164 or RFC 5424 header in Rust from `Record::time()` and `SyslogContext`, `PosixSyslog` delegates header generation (`<PRI>`, timestamp, `ident`, and `[pid]`) to the C library's `syslog(3)` implementation at call time using the current OS clock and process-wide `openlog(3)` state (so buffered `Async` dispatch stamps the `syslog(3)` call time rather than preserving the original `Record::time()`). Call `posix_openlog` once at startup (and `posix_closelog` on shutdown if needed) when process-wide options such as `PosixSyslogOptions::PID`, `ident`, or a default `Facility` are desired.

## Message format, payload layout, and severity mapping

- **Envelope ownership**: `SocketSyslog` formats the RFC 3164 or RFC 5424 header in Rust from `Record::time()` and `SyslogContext` (in `SyslogFormat::Rfc5424`, `MSGID` and `STRUCTURED-DATA` are emitted as `-`), whereas `PosixSyslog` passes only the priority and message body to `libc` `syslog(3)`, which prepends the local syslog header at call time.
- **Payload-only default**: Without `SocketSyslogBuilder::layout` or `PosixSyslogBuilder::layout`, both `SocketSyslog` and `PosixSyslog` emit only `Record::payload()` as the message body (`MSG`); `Record::key_values()`, `Diagnostic` entries, and source location metadata (`module_path`, `file`, `line`) are omitted.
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

- [Rust API documentation](https://docs.rs/logforth-append-syslog/0.4.0/logforth_append_syslog/)
- [`logforth-syslog`](https://docs.rs/logforth-syslog/0.1.0/logforth_syslog/)
- [Logforth facade crate](https://docs.rs/logforth/0.30.1/logforth/)

## License

Licensed under the Apache License, Version 2.0.
