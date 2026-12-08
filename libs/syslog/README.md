# Logforth Syslog

`logforth-syslog` provides [`SyslogContext`](https://docs.rs/logforth-syslog/0.1.0/logforth_syslog/struct.SyslogContext.html), [`format_rfc3164`](https://docs.rs/logforth-syslog/0.1.0/logforth_syslog/fn.format_rfc3164.html), [`format_rfc5424`](https://docs.rs/logforth-syslog/0.1.0/logforth_syslog/fn.format_rfc5424.html), [`Sender`](https://docs.rs/logforth-syslog/0.1.0/logforth_syslog/enum.Sender.html), and a Unix `posix` module for [RFC 3164](https://datatracker.ietf.org/doc/html/rfc3164) and [RFC 5424](https://datatracker.ietf.org/doc/html/rfc5424) message formatting, socket delivery ([RFC 6587](https://datatracker.ietf.org/doc/html/rfc6587) / [RFC 5425](https://datatracker.ietf.org/doc/html/rfc5425)), and POSIX `<syslog.h>` via `libc`.

This crate does not depend on `logforth-core` and can be used independently by any application or logging integration. Applications using Logforth pipelines should enable [`logforth-append-syslog`](https://crates.io/crates/logforth-append-syslog) (or the `append-syslog` feature on [`logforth`](https://crates.io/crates/logforth)).

## Quick start

```shell
cargo add logforth-syslog
```

```rust,no_run
use std::time::SystemTime;

use logforth_syslog::Facility;
use logforth_syslog::SdElement;
use logforth_syslog::SdParam;
use logforth_syslog::Severity;
use logforth_syslog::SyslogContext;
use logforth_syslog::UdpSender;
use logforth_syslog::format_rfc5424;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let context = SyslogContext::from_system()
        .with_facility(Facility::Daemon)
        .with_app_name("billing");

    let params = [SdParam::new("order", "42")?];
    let sd = [SdElement::new("req@32473", &params)?];

    let mut buf = Vec::new();
    format_rfc5424(
        &mut buf,
        &context,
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

`logforth-syslog` separates protocol formatting and socket I/O from the process-global POSIX `<syslog.h>` C library interface:

| Layer               | Types and functions                                                                                                                 | Scope                                                                                                                            |
| :------------------ | :---------------------------------------------------------------------------------------------------------------------------------- | :------------------------------------------------------------------------------------------------------------------------------- |
| Priority model      | `Facility`, `Severity`, `ParseError`                                                                                                | Standard 24 facilities (`0..=23`), 8 severities (`0..=7`), numeric `<PRI>` encoding, and case-insensitive `FromStr` parsing.     |
| Message formatting  | `SyslogContext`, `SdElement`, `SdParam`, `FormatError`, `FormatErrorKind`, `format_rfc3164`, `format_rfc5424`                       | Buffer-reusing byte formatters accepting explicit `SystemTime` timestamps.                                                       |
| Senders and framing | `Framing`, `UdpSender`, `TcpSender`, `TcpTlsSender`, `UnixDatagramSender` (`cfg(unix)`), `UnixStreamSender` (`cfg(unix)`), `Sender` | Framed and datagram delivery over UDP, TCP, TCP+TLS, and Unix domain sockets with lazy reconnect on stream transports.           |
| POSIX `<syslog.h>`  | `posix::{LogOptions, openlog, syslog, closelog}` (`cfg(unix)`)                                                                      | Direct FFI wrapper over POSIX `openlog(3)`, `syslog(3)`, and `closelog(3)` with NUL sanitization.                                |

- **RFC 3164 (`format_rfc3164`)**: Emits `<PRI>Mmm dd hh:mm:ss [HOSTNAME ]TAG[PID]: MSG` in the caller-supplied `jiff::tz::TimeZone`, with `jiff` re-exported at the crate root. When `SyslogContext::hostname()` is `None`, such as with `SyslogContext::from_system().without_hostname()` or `SyslogContext::empty()`, the `HOSTNAME` token is omitted rather than emitting `-`, matching `glibc` `syslog(3)` so local Unix daemons such as rsyslog (`imuxsock`) and `systemd-journald` parse `TAG` and `PID` accurately.
- **RFC 5424 (`format_rfc5424`)**: Emits `<PRI>1 TIMESTAMP HOSTNAME APP-NAME PROCID MSGID STRUCTURED-DATA [MSG]` with microsecond UTC timestamps, `PRINTUSASCII` header sanitization and length bounds (RFC 5424 §6.2), validated `SD-ID` / `PARAM-NAME` tokens with `\"`, `\\`, and `\]` escaping (RFC 5424 §6.3), and an automatic UTF-8 BOM (`0xEF 0xBB 0xBF`) only when `MSG` is non-empty, valid UTF-8 containing non-ASCII characters without an existing BOM (RFC 5424 §6.4).
- **POSIX `<syslog.h>` (`cfg(unix)`)**: `posix::openlog` takes `Option<&'static CStr>` for `ident`, such as `Some(c"my-daemon")`, `posix::closelog` resets the descriptor, and `posix::syslog` replaces interior NUL bytes with spaces before passing the message to `syslog(3)`.

## Transports, framing, and TLS

- **Framing (`Framing`)**: Supports `LineFeed` (`\n`, which is `Framing::default()`), `CarriageReturnLineFeed` (`\r\n`), `Nul` (`\0`), and `OctetCounting` (`<len> <msg>`, RFC 6587 §3.4.1 and RFC 5425 §4.3, default for `TcpTlsSender::connect`); `TcpSender` and `UnixStreamSender` take an explicit `Framing` argument, while `Sender::unix` and `Sender::unix_default` (probing `/dev/log`, `/var/run/syslog`, and `/var/run/log`) use `LineFeed` when falling back to a stream socket. Trailer-framed modes replace interior frame-delimiter bytes (`\r`, `\n`, or `\0`) with spaces so multi-line messages cannot split or forge syslog frames, whereas `OctetCounting` preserves interior newlines verbatim.
- **Direct socket senders (`UdpSender`, `TcpSender`, `UnixDatagramSender`, `UnixStreamSender`)**: Operate directly on `std` sockets. `UnixDatagramSender` sends each datagram to the configured socket path so daemon restarts and socket rebinds recover automatically. Use `TcpSender::connect_with` or `TcpTlsSender::connect_with` when you need custom timeouts, socket options, or per-reconnect DNS resolution.
- **TCP over TLS (`TcpTlsSender::connect(addr, handshake)`)**: Rather than requiring Cargo features for a specific TLS implementation such as `rustls` or `native-tls`, `TcpTlsSender` resolves `addr`, manages connecting and reconnecting the underlying `std::net::TcpStream`, and passes each connected `TcpStream` to your `handshake` closure to wrap it in a TLS session:

```rust,ignore
use std::io;
use std::sync::Arc;

use logforth_syslog::TcpTlsSender;
use rustls::ClientConfig;
use rustls::ClientConnection;
use rustls::StreamOwned;
use rustls::pki_types::ServerName;

fn connect_rustls(config: Arc<ClientConfig>) -> io::Result<TcpTlsSender> {
    let server_name = ServerName::try_from("logs.example.com")
        .map_err(io::Error::other)?
        .to_owned();
    TcpTlsSender::connect("logs.example.com:6514", move |mut tcp| {
        let mut conn = ClientConnection::new(Arc::clone(&config), server_name.clone())
            .map_err(io::Error::other)?;
        conn.complete_io(&mut tcp)?;
        Ok(StreamOwned::new(conn, tcp))
    })
}
```

```rust,ignore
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

- [Rust API documentation](https://docs.rs/logforth-syslog/0.1.0/logforth_syslog/)
- [`logforth-append-syslog`](https://docs.rs/logforth-append-syslog/0.5.0/logforth_append_syslog/) (`Append` integration for `logforth-core`)

## License

Licensed under the Apache License, Version 2.0.
