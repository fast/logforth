# Logforth Syslog

`logforth-syslog` provides [`SyslogHeader`](https://docs.rs/logforth-syslog/0.2.0/logforth_syslog/struct.SyslogHeader.html), [`format_rfc3164`](https://docs.rs/logforth-syslog/0.2.0/logforth_syslog/fn.format_rfc3164.html), [`format_rfc5424`](https://docs.rs/logforth-syslog/0.2.0/logforth_syslog/fn.format_rfc5424.html), [`Sender`](https://docs.rs/logforth-syslog/0.2.0/logforth_syslog/enum.Sender.html), and a Unix `posix` module for [RFC 3164](https://datatracker.ietf.org/doc/html/rfc3164) and [RFC 5424](https://datatracker.ietf.org/doc/html/rfc5424) message formatting, socket delivery ([RFC 6587](https://datatracker.ietf.org/doc/html/rfc6587) / [RFC 5425](https://datatracker.ietf.org/doc/html/rfc5425)), and POSIX `<syslog.h>` via `libc`.

This crate does not depend on `logforth-core` and can be used independently by any application or logging integration. Applications using Logforth pipelines should enable [`logforth-append-syslog`](https://crates.io/crates/logforth-append-syslog) (or the `append-syslog` feature on [`logforth`](https://crates.io/crates/logforth)).

## Quick start

```shell
cargo add logforth-syslog
```

```rust
use std::time::SystemTime;

use logforth_syslog::Facility;
use logforth_syslog::SdElement;
use logforth_syslog::SdParam;
use logforth_syslog::Severity;
use logforth_syslog::SyslogHeader;
use logforth_syslog::UdpSender;
use logforth_syslog::format_rfc5424;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let header = SyslogHeader::from_system()
        .with_facility(Facility::Daemon)
        .with_app_name("billing");

    let params = [SdParam::new("order", "42")?];
    let sd = [SdElement::new("req@32473", &params)?];

    let mut buf = Vec::new();
    format_rfc5424(
        &mut buf,
        &header,
        Severity::Informational,
        SystemTime::now(),
        Some("ORDER_CREATED"),
        &sd,
        b"payment authorized",
    )?;

    let sender = UdpSender::connect("127.0.0.1:514")?;
    sender.send(&buf)?;
    Ok(())
}
```

Runnable scenarios live in [`examples/rfc5424.rs`](examples/rfc5424.rs) and [`examples/posix.rs`](examples/posix.rs).

## Overview and formatting

`logforth-syslog` separates protocol formatting and socket I/O from the process-global POSIX `<syslog.h>` interface:

| Layer               | Types and functions                                                                                                                 | Scope                                                                                                                  |
| :------------------ | :---------------------------------------------------------------------------------------------------------------------------------- | :--------------------------------------------------------------------------------------------------------------------- |
| Priority model      | `Facility`, `Severity`, `ParseError`                                                                                                | 24 facilities (`0..=23`), 8 severities (`0..=7`), numeric `<PRI>` encoding, and case-insensitive `FromStr` parsing.    |
| Message formatting  | `SyslogHeader`, `UtcOffset`, `SdElement`, `SdParam`, `FormatError`, `FormatErrorKind`, `format_rfc3164`, `format_rfc5424`           | Buffer-reusing byte formatters accepting explicit `SystemTime` timestamps.                                             |
| Senders and framing | `Framing`, `UdpSender`, `TcpSender`, `TcpTlsSender`, `UnixDatagramSender` (`cfg(unix)`), `UnixStreamSender` (`cfg(unix)`), `Sender` | Framed and datagram delivery over UDP, TCP, TCP+TLS, and Unix domain sockets with lazy reconnect on stream transports. |
| POSIX `<syslog.h>`  | `posix::{LogOptions, openlog, syslog, closelog}` (`cfg(unix)`)                                                                      | Direct FFI wrapper over POSIX `openlog(3)`, `syslog(3)`, and `closelog(3)` with NUL sanitization.                      |

- **RFC 3164 (`format_rfc3164`)**: Emits `<PRI>Mmm dd hh:mm:ss [HOSTNAME ]TAG[PID]: MSG` at a caller-supplied `UtcOffset` (`UtcOffset::UTC` or `UtcOffset::from_seconds`). Omitting `hostname` skips the `HOSTNAME` token (matching `glibc` `syslog(3)`) so local daemons such as rsyslog and `systemd-journald` parse `TAG` and `PID` accurately.
- **RFC 5424 (`format_rfc5424`)**: Emits microsecond UTC timestamps, sanitized `PRINTUSASCII` headers (RFC 5424 §6.2), validated and escaped `STRUCTURED-DATA` (RFC 5424 §6.3), and a UTF-8 BOM only for non-empty, unmarked non-ASCII UTF-8 messages while rejecting BOM-prefixed invalid UTF-8 (RFC 5424 §6.4).
- **POSIX `<syslog.h>` (`cfg(unix)`)**: `posix::openlog` takes `Option<&'static CStr>` for `ident`, `posix::closelog` resets the descriptor, and `posix::syslog` replaces interior NUL bytes with spaces before calling `syslog(3)`.

## Transports, framing, and TLS

- **Framing (`Framing`)**: Supports `LineFeed` (default), `CarriageReturnLineFeed`, `Nul`, and `OctetCounting` (RFC 6587 / RFC 5425, default for `TcpTlsSender::connect`). Trailer modes replace interior delimiter bytes with spaces; `OctetCounting` preserves newlines verbatim.
- **Socket senders**: `UdpSender`, `TcpSender`, `UnixDatagramSender`, and `UnixStreamSender` operate directly on `std` sockets (each with `from_socket` / `from_stream` for caller-configured sockets). `UnixDatagramSender::connect` sends by path so daemon restarts recover automatically.
- **Local Unix sockets**: `Sender::unix(path)` connects by datagram or falls back to a `Nul`-framed stream (common paths: `/dev/log` on Linux, `/var/run/log` on BSD). On macOS, prefer `posix` when process-global `syslog(3)` suffices.
- **Custom dialers**: Use `connect_with` (or deferred-connect `from_dialer`) on `TcpSender`, `TcpTlsSender`, and `UnixStreamSender` when you need custom timeouts, socket options, per-reconnect DNS resolution, or startup when the collector is unreachable.

## TCP over TLS

`TcpTlsSender::connect` opens a TCP connection and calls your `handshake` closure on each connection, including reconnects. The closure authenticates the collector and returns a `Write + Send + 'static` stream. The sender flushes each frame and keeps the session open.

[RFC 5425 section 4.4](https://www.rfc-editor.org/rfc/rfc5425.html#section-4.4) requires a TLS `close_notify` alert before closing the connection. In [rustls 0.23](https://docs.rs/rustls/0.23.42/rustls/), `send_close_notify` queues the alert. The wrapper below flushes it when the sender drops the stream. Shutdown is best effort because `Drop` cannot report errors.

This example connects to a collector on `127.0.0.1:6514` with a certificate valid for `localhost`. Put its issuing CA certificate in `ca.pem`.

```rust
use std::io;
use std::io::Write;
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use logforth_syslog::TcpTlsSender;
use rustls::ClientConfig;
use rustls::ClientConnection;
use rustls::RootCertStore;
use rustls::StreamOwned;
use rustls::pki_types::CertificateDer;
use rustls::pki_types::ServerName;
use rustls::pki_types::pem::PemObject;

struct TlsWriter(StreamOwned<ClientConnection, TcpStream>);

impl Write for TlsWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Drop for TlsWriter {
    fn drop(&mut self) {
        self.0.conn.send_close_notify();
        let _ = self.0.flush();
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from_pem_file("ca.pem")?)?;
    let config = Arc::new(
        ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth(),
    );
    let name = ServerName::try_from("localhost")?;
    let mut sender = TcpTlsSender::connect("127.0.0.1:6514", move |mut tcp| {
        tcp.set_write_timeout(Some(Duration::from_secs(5)))?;
        let mut conn = ClientConnection::new(Arc::clone(&config), name.clone())
            .map_err(io::Error::other)?;
        conn.complete_io(&mut tcp)?;
        Ok(TlsWriter(StreamOwned::new(conn, tcp)))
    })?;

    sender.send(b"<13>1 - - billing - - - ready")?;
    drop(sender);
    Ok(())
}
```

The following [native-tls](https://docs.rs/native-tls/0.2.18/native_tls/) example shows the handshake. For explicit shutdown, wrap the returned stream as above and call `TlsStream::shutdown` in `drop`.

```rust
use std::io;

use logforth_syslog::TcpTlsSender;
use native_tls::TlsConnector;

fn connect_native_tls(connector: TlsConnector) -> io::Result<TcpTlsSender> {
    TcpTlsSender::connect("logs.example.com:6514", move |tcp| {
        connector.connect("logs.example.com", tcp).map_err(io::Error::other)
    })
}
```

## Documentation

- [Rust API documentation](https://docs.rs/logforth-syslog/0.2.0/logforth_syslog/)
- [`logforth-append-syslog`](https://docs.rs/logforth-append-syslog/0.6.0/logforth_append_syslog/) (`Append` integration for `logforth-core`)

## License

Licensed under the Apache License, Version 2.0.
