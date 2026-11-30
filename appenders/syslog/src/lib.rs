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

//! [`SocketSyslog`] formats log records as [RFC 3164] (default) or [RFC 5424] syslog messages and
//! sends them over UDP, TCP, TLS over TCP, or Unix domain sockets. On Unix,
//! `PosixSyslog` delivers records through the process-wide POSIX `syslog(3)` facility.
//!
//! [RFC 3164]: https://datatracker.ietf.org/doc/html/rfc3164
//! [RFC 5424]: https://datatracker.ietf.org/doc/html/rfc5424
//!
//! # Transports, framing, and TLS
//!
//! Datagrams carry one message per packet. Plain TCP and Unix streams default to line-feed framing.
//! [`SocketSyslogBuilder::tcp_tls`] resolves the address once and connects over TCP. Its closure
//! wraps each connected [`TcpStream`](std::net::TcpStream) in a TLS session and can set socket options first.
//! After a write or flush error, the next record opens a new TCP connection and runs the closure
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
//! # Message format and severity mapping
//!
//! Each [`Level`](logforth_core::record::Level) maps to a syslog severity and numeric code.
//!
//! | `Level`                            | Syslog severity | Code |
//! | :--------------------------------- | :-------------- | :--- |
//! | `Fatal..=Fatal4`                   | `EMERGENCY`     | 0    |
//! | `Error3`, `Error4`                 | `ALERT`         | 1    |
//! | `Error2`                           | `CRITICAL`      | 2    |
//! | `Error`                            | `ERROR`         | 3    |
//! | `Warn..=Warn4`                     | `WARNING`       | 4    |
//! | `Info2..=Info4`                    | `NOTICE`        | 5    |
//! | `Info`                             | `INFORMATIONAL` | 6    |
//! | `Debug..=Debug4`, `Trace..=Trace4` | `DEBUG`         | 7    |
//!
//! Without [`SocketSyslogBuilder::layout`], the `MSG` body contains only [`Record::payload`](logforth_core::record::Record::payload).
//! Configure a [`Layout`](logforth_core::Layout) such as logfmt or JSON to serialize [`Record::key_values`](logforth_core::record::Record::key_values) and
//! [`Diagnostic`](logforth_core::Diagnostic) entries into `MSG`. In [`SyslogFormat::Rfc5424`], `MSGID` and `STRUCTURED-DATA`
//! are emitted as `-`.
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
//! let logger = logforth_core::builder()
//!     .dispatch(|d| d.append(append))
//!     .build();
//! logforth_core::info!(logger, "server started");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

pub extern crate jiff;

pub use logforth_syslog::Facility;
pub use logforth_syslog::Framing;
pub use logforth_syslog::ParseError;
pub use logforth_syslog::Severity;
pub use logforth_syslog::SyslogContext;

mod socket;
pub use self::socket::SocketSyslog;
pub use self::socket::SocketSyslogBuilder;
pub use self::socket::SyslogFormat;

#[cfg(unix)]
pub mod posix {
    //! Process-global POSIX `<syslog.h>` configuration hooks (`openlog(3)` and `closelog(3)`).
    pub use logforth_syslog::posix::LogOptions;
    pub use logforth_syslog::posix::closelog;
    pub use logforth_syslog::posix::openlog;
}

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use self::unix::PosixSyslog;
#[cfg(unix)]
pub use self::unix::PosixSyslogBuilder;
