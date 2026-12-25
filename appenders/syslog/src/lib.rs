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
//! [`SocketSyslogBuilder::tcp_tls`] defaults to RFC 5424 messages with RFC 5425 octet-counting
//! framing. After a write or flush error, the appender reconnects on the next record.
//! Your closure authenticates the collector on each connection and returns a stream that
//! handles TLS shutdown when dropped.
//!
//! # Message format, body layout, and severity mapping
//!
//! [`SocketSyslog`] formats the RFC 3164 or RFC 5424 header in Rust using
//! [`Record::time`](logforth_core::record::Record::time) and [`SyslogHeader`]. With
//! [`SyslogFormat::Rfc5424`], `MSGID` and `STRUCTURED-DATA` are always `-`. On Unix, `PosixSyslog`
//! passes only the priority and message body to libc's `syslog(3)`. The C library prepends `<PRI>`,
//! a timestamp from the OS clock, and the ident and optional `[pid]` configured through
//! `posix_openlog`. When wrapped in `Async`, this timestamp reflects the time of the `syslog(3)`
//! call rather than the record time.
//!
//! Without [`SocketSyslogBuilder::layout`] or `PosixSyslogBuilder::layout`, both appenders emit
//! only [`Record::message`](logforth_core::record::Record::message) as the message body (`MSG`).
//! An unset message produces an empty `MSG`. They omit
//! [`Record::attributes`](logforth_core::record::Record::attributes),
//! [`Context`] entries, and source location. Configure
//! `.layout(...)` with `JsonLayout::new()` or `LogfmtLayout::new()` for structured output. To
//! include those fields in uncolored text without repeating the header timestamp, use
//! `TextLayout::new().no_timestamp()`.
//!
//! Each [`Level`] maps to a [`Severity`] and numeric code.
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
//! use logforth_core::LoggerBuilder;
//! use logforth_core::record::Level;
//! use logforth_core::record::Message;
//! use logforth_core::record::RecordBuilder;
//!
//! let server = UdpSocket::bind("127.0.0.1:0")?;
//! let append = SocketSyslogBuilder::udp(server.local_addr()?)?.build();
//! let logger = LoggerBuilder::new().append(append).build();
//! let record = RecordBuilder::now()
//!     .level(Level::Info)
//!     .message(Message::new("server started"))
//!     .build();
//! logger.log(&record);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use std::io::Write as _;

use logforth_core::context::Context;
use logforth_core::error::Error;
use logforth_core::layout::Layout;
use logforth_core::record::Level;
use logforth_core::record::Record;

pub extern crate jiff;

pub use logforth_syslog::Facility;
pub use logforth_syslog::Framing;
pub use logforth_syslog::ParseError;
pub use logforth_syslog::Severity;
pub use logforth_syslog::SyslogHeader;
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

fn format_message<'a>(
    layout: Option<&dyn Layout>,
    record: &Record<'a>,
    ctx: &dyn Context,
    buf: &'a mut Vec<u8>,
) -> Result<&'a [u8], Error> {
    if let Some(layout) = layout {
        layout.format(record, ctx, buf)?;
    } else if let Some(message) = record.message() {
        if let Some(s) = message.as_str() {
            return Ok(s.as_bytes());
        }
        write!(buf, "{message}")
            .map_err(|err| Error::new("failed to format syslog message").with_source(err))?;
    } else {
        return Ok(b"");
    }
    Ok(buf.as_slice())
}

// @see https://opentelemetry.io/docs/specs/otel/logs/data-model-appendix/#appendix-b-severitynumber-example-mappings
fn log_level_to_syslog_severity(level: Level) -> Severity {
    match level {
        Level::Fatal | Level::Fatal2 | Level::Fatal3 | Level::Fatal4 => Severity::Emergency,
        Level::Error3 | Level::Error4 => Severity::Alert,
        Level::Error2 => Severity::Critical,
        Level::Error => Severity::Error,
        Level::Warn | Level::Warn2 | Level::Warn3 | Level::Warn4 => Severity::Warning,
        Level::Info2 | Level::Info3 | Level::Info4 => Severity::Notice,
        Level::Info => Severity::Informational,
        Level::Debug
        | Level::Debug2
        | Level::Debug3
        | Level::Debug4
        | Level::Trace
        | Level::Trace2
        | Level::Trace3
        | Level::Trace4 => Severity::Debug,
    }
}
