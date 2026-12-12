// Copyright 2024 FastLabs Developers
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

#![cfg_attr(docsrs, feature(doc_cfg))]
#![deny(missing_docs)]

//! [`SocketSyslog`] defaults to [RFC 5424] over UDP (including broadcast), TCP, and TLS over TCP.
//! Unix domain sockets default to [RFC 3164] with timestamps in the system local time zone and
//! the hostname omitted. On Unix, `PosixSyslog` delivers records through the process-wide
//! POSIX `syslog(3)` facility.
//!
//! [RFC 3164]: https://datatracker.ietf.org/doc/html/rfc3164
//! [RFC 5424]: https://datatracker.ietf.org/doc/html/rfc5424
//!
//! # Transports, framing, and TLS
//!
//! Datagrams carry one message per packet. Plain TCP and `SocketSyslogBuilder::unix_stream`
//! default to line-feed framing. The stream fallback in `SocketSyslogBuilder::unix` uses NUL
//! framing.
//!
//! [`SocketSyslogBuilder::tcp_tls`] resolves the address once and connects over TCP. Its closure
//! wraps each connected [`TcpStream`](std::net::TcpStream) in a TLS session and can set socket options first.
//! After a send error, the next record opens a new TCP connection and runs the closure
//! again. TLS defaults to RFC 5424 messages with RFC 5425 octet-counting framing.
//!
//! With an application-configured rustls client:
//!
//! ```rust,ignore
//! use std::io;
//! use std::sync::Arc;
//!
//! use logforth_append_syslog::{SocketSyslog, SocketSyslogBuilder};
//! use rustls::pki_types::ServerName;
//! use rustls::{ClientConfig, ClientConnection, StreamOwned};
//!
//! fn connect(config: Arc<ClientConfig>) -> Result<SocketSyslog, Box<dyn std::error::Error>> {
//!     let name = ServerName::try_from("logs.example.com").map_err(io::Error::other)?;
//!     Ok(SocketSyslogBuilder::tcp_tls("logs.example.com:6514", move |mut tcp| {
//!         tcp.set_nodelay(true)?;
//!         let mut conn = ClientConnection::new(Arc::clone(&config), name.clone())
//!             .map_err(io::Error::other)?;
//!         conn.complete_io(&mut tcp)?;
//!         Ok(StreamOwned::new(conn, tcp))
//!     })?.build())
//! }
//! ```
//!
//! With a native-tls connector:
//!
//! ```rust,ignore
//! use std::io;
//!
//! use logforth_append_syslog::{SocketSyslog, SocketSyslogBuilder};
//! use native_tls::TlsConnector;
//!
//! fn connect(connector: TlsConnector) -> Result<SocketSyslog, Box<dyn std::error::Error>> {
//!     Ok(SocketSyslogBuilder::tcp_tls("logs.example.com:6514", move |tcp| {
//!         connector.connect("logs.example.com", tcp).map_err(io::Error::other)
//!     })?.build())
//! }
//! ```
//!
//! # Message format, payload layout, and severity mapping
//!
//! [`SocketSyslog`] formats the RFC 3164 or RFC 5424 header in Rust using
//! [`Record::time`](logforth_core::record::Record::time) and [`SyslogContext`].
//! With [`SyslogFormat::Rfc5424`], `MSGID` comes from the string value of `"event_name"` in
//! [`Record::key_values`](logforth_core::record::Record::key_values). A missing, empty, or
//! non-string value yields `-`. `STRUCTURED-DATA` is always `-`.
//! On Unix, `PosixSyslog` passes only the priority and message body to libc's `syslog(3)`.
//! The C library prepends `<PRI>`, a timestamp from the OS clock, and the ident and optional
//! `[pid]` configured through `posix_openlog`. When wrapped in `Async`, this timestamp
//! reflects the time of the `syslog(3)` call rather than the record time.
//!
//! Without [`SocketSyslogBuilder::layout`] or `PosixSyslogBuilder::layout`, both appenders emit
//! only [`Record::payload`](logforth_core::record::Record::payload) as the message body (`MSG`).
//! They omit [`Record::key_values`](logforth_core::record::Record::key_values),
//! [`Diagnostic`](logforth_core::diagnostic::Diagnostic) entries, and source location. Configure `.layout(...)`
//! with `JsonLayout::new()` or `LogfmtLayout::new()` for structured output. To include those
//! fields in uncolored text without repeating the header timestamp, use
//! `TextLayout::new().no_timestamp()`.
//!
//! Each [`Level`](logforth_core::record::Level) maps to a [`Severity`] and numeric code.
//!
//! | `Level`                            | Syslog severity | Code |
//! | :--------------------------------- | :-------------- | :--- |
//! | `Fatal..=Fatal4`                   | `Emergency`     | 0    |
//! | `Error3`, `Error4`                 | `Alert`         | 1    |
//! | `Error2`                           | `Critical`      | 2    |
//! | `Error`                            | `Error`         | 3    |
//! | `Warn..=Warn4`                     | `Warning`       | 4    |
//! | `Info2..=Info4`                    | `Notice`        | 5    |
//! | `Info`                             | `Informational` | 6    |
//! | `Debug..=Debug4`, `Trace..=Trace4` | `Debug`         | 7    |
//!
//! # Examples
//!
//! ```
//! use std::net::UdpSocket;
//!
//! use logforth_append_syslog::SocketSyslogBuilder;
//!
//! let server = UdpSocket::bind("127.0.0.1:0")?;
//! let append = SocketSyslogBuilder::udp(server.local_addr()?)?.build();
//! let logger = logforth_core::builder().append(append).build();
//! logforth_core::info!(logger, "server started");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

pub extern crate jiff;

pub use logforth_syslog::Facility;
pub use logforth_syslog::Framing;
pub use logforth_syslog::ParseError;
pub use logforth_syslog::Severity;
pub use logforth_syslog::SyslogContext;
#[cfg(unix)]
pub use logforth_syslog::posix::LogOptions as PosixSyslogOptions;
#[cfg(unix)]
pub use logforth_syslog::posix::closelog as posix_closelog;
#[cfg(unix)]
pub use logforth_syslog::posix::openlog as posix_openlog;

mod socket;
pub use self::socket::SocketSyslog;
pub use self::socket::SocketSyslogBuilder;
pub use self::socket::SyslogFormat;

#[cfg(unix)]
mod posix;
#[cfg(unix)]
pub use self::posix::PosixSyslog;
#[cfg(unix)]
pub use self::posix::PosixSyslogBuilder;
