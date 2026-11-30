# Logforth Syslog

`logforth-syslog` is a standalone syslog library for Rust providing [RFC 3164](https://datatracker.ietf.org/doc/html/rfc3164) and [RFC 5424](https://datatracker.ietf.org/doc/html/rfc5424) wire formatting, datagram and reconnectable stream transports ([RFC 6587](https://datatracker.ietf.org/doc/html/rfc6587) / [RFC 5425](https://datatracker.ietf.org/doc/html/rfc5425)), and a Unix POSIX `syslog(3)` backend via `libc`. It does not depend on `logforth-core` and can be used independently by any application or logging integration.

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

Runnable wire-transport and native `libc` scenarios live in [`examples/`](examples).

## Architecture

`logforth-syslog` separates wire-protocol formatting and socket I/O from the process-global POSIX C library interface:

| Layer               | Types and functions                                                                            | Scope                                                                                                                                                       |
| :------------------ | :--------------------------------------------------------------------------------------------- | :---------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Priority model      | `Facility`, `Severity`, `ParseError`                                                           | Standard 24 facilities (`0..=23`), 8 severities (`0..=7`), numeric `<PRI>` encoding, and case-insensitive `FromStr` parsing.                                |
| Wire formatting     | `SyslogContext`, `SdElement`, `SdParam`, `FormatError`, `format_rfc3164`, `format_rfc5424`     | Buffer-reusing byte formatters accepting explicit `SystemTime` timestamps without hidden `now()` calls or per-message allocations.                          |
| Wire transports     | `StreamFraming`, `UdpSender`, `StreamSender`, `UnixDatagramSender` (`cfg(unix)`), `WireSender` | Unbuffered single-write delivery over UDP, TCP, Unix sockets, and caller-supplied stream connectors (such as `rustls` or `native-tls`) with lazy reconnect. |
| Native Unix backend | `native::{LogOptions, open, write, close}` (`cfg(unix)`)                                       | Direct FFI wrapper over POSIX `openlog(3)`, `syslog(3)`, and `closelog(3)` using format-string-safe `"%s"` calls and NUL sanitization.                      |

## Wire formatting details

- **RFC 3164 (`format_rfc3164`)**: Emits `<PRI>Mmm dd hh:mm:ss [HOSTNAME ]TAG[PID]: MSG` in the caller-supplied `jiff::tz::TimeZone` (`jiff` is re-exported at the crate root). When `SyslogContext::hostname()` is `None` (as in `SyslogContext::local_system()`), the `HOSTNAME` token is omitted rather than emitting `-`, matching `glibc` `syslog(3)` so local Unix daemons such as `systemd-journald` (`imuxsock`) parse `TAG` and `PID` accurately.
- **RFC 5424 (`format_rfc5424`)**: Emits `<PRI>1 TIMESTAMP HOSTNAME APP-NAME PROCID MSGID STRUCTURED-DATA [MSG]` with microsecond UTC timestamps, `PRINTUSASCII` header sanitization and length bounds (RFC 5424 §6.2), validated `SD-ID` / `PARAM-NAME` tokens with `\"`, `\\`, and `\]` escaping (RFC 5424 §6.3), and an automatic UTF-8 BOM (`0xEF 0xBB 0xBF`) only when `MSG` is non-empty, valid UTF-8 containing non-ASCII characters without an existing BOM (RFC 5424 §6.4).

## Transports, framing, and TLS

- **Stream framing (`StreamFraming`)**: Supports `LineFeed` (`\n`, default for TCP and Unix stream sockets), `CarriageReturnLineFeed` (`\r\n`), `Nul` (`\0`), and `OctetCounting` (`<len> <msg>`, RFC 6587 §3.4.1 / RFC 5425 §4.3). Trailer-framed modes replace interior frame-delimiter bytes (`\r`/`\n` or `\0`) with spaces so multi-line messages cannot split or forge syslog frames; `OctetCounting` preserves interior newlines verbatim.
- **Bring-your-own TLS (`StreamSender::tls` / `StreamSender::connect`)**: Instead of coupling workspace Cargo features to a specific TLS stack (`rustls` crypto provider or `native-tls` OpenSSL), `StreamSender` accepts any reconnectable connector closure `FnMut() -> io::Result<W>` returning `W: io::Write + Send + 'static`. On write or flush failure, `StreamSender` drops the broken stream and invokes the connector once on the next `send`.

## Native Unix `syslog(3)` (`cfg(unix)`)

On Unix systems (especially macOS Unified Logging / Apple System Log where `/var/run/syslog` behaves differently from `syslog(3)`, or restricted sandboxes without direct socket paths), `logforth_syslog::native` calls `libc::syslog` directly:

- `native::open` and `native::close` wrap `openlog(3)` and `closelog(3)` and mutate process-global C library state; `ident` takes `Option<&'static CStr>` (such as `Some(c"my-daemon")`) so the pointer remains valid for the lifetime of the open log descriptor without hidden global leaks.
- `native::write` formats small messages on a 512-byte stack buffer (falling back to heap allocation only for longer payloads), replaces interior NUL bytes with spaces, and passes a constant `c"%s"` format string to prevent format-string vulnerabilities.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-syslog)
- [`logforth-append-syslog`](../../appenders/syslog) (`Append` integration for `logforth-core`)

## License

Licensed under the Apache License, Version 2.0.
