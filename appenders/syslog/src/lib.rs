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
//! sends them over UDP, TCP, caller-provided streams, or Unix domain sockets. On Unix,
//! `PosixSyslog` delivers records through the process-wide POSIX `syslog(3)` facility.
//!
//! [RFC 3164]: https://datatracker.ietf.org/doc/html/rfc3164
//! [RFC 5424]: https://datatracker.ietf.org/doc/html/rfc5424
//!
//! # Transports and framing
//!
//! Datagrams carry one message per packet. TCP and Unix streams default to line-feed framing.
//! For TLS, pass a closure that establishes a TLS session to [`SocketSyslogBuilder::tls`]. The
//! sender uses RFC 5424 messages and octet-counting framing by default and can reconnect using the
//! same closure. [`SocketSyslogBuilder::stream`] accepts custom stream connectors.
//!
//! # Message format and severity mapping
//!
//! Each [`Level`] maps to a syslog severity and numeric code.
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
//! Without [`SocketSyslogBuilder::layout`], the `MSG` body contains only [`Record::payload`].
//! Configure a [`Layout`] such as logfmt or JSON to serialize [`Record::key_values`] and
//! [`Diagnostic`] entries into `MSG`. In [`SyslogFormat::Rfc5424`], `MSGID` and `STRUCTURED-DATA`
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

#[cfg(unix)]
use std::fmt::Write as _;
use std::io;
use std::io::Write as _;
use std::net::ToSocketAddrs;
use std::net::UdpSocket;
#[cfg(unix)]
use std::path::Path;
use std::sync::Mutex;

use jiff::tz::TimeZone;
use logforth_core::Append;
use logforth_core::Diagnostic;
use logforth_core::Error;
use logforth_core::Layout;
use logforth_core::record::Level;
use logforth_core::record::Record;
pub use logforth_syslog::Facility;
pub use logforth_syslog::Framing;
pub use logforth_syslog::ParseError;
use logforth_syslog::Sender;
pub use logforth_syslog::Severity;
use logforth_syslog::StreamSender;
pub use logforth_syslog::SyslogContext;
use logforth_syslog::TcpSender;
use logforth_syslog::UdpSender;
#[cfg(unix)]
use logforth_syslog::UnixDatagramSender;
#[cfg(unix)]
use logforth_syslog::UnixStreamSender;

pub extern crate jiff;

#[cfg(unix)]
pub mod posix {
    //! Process-global POSIX `<syslog.h>` configuration hooks (`openlog(3)` and `closelog(3)`).
    pub use logforth_syslog::posix::LogOptions;
    pub use logforth_syslog::posix::closelog;
    pub use logforth_syslog::posix::openlog;
}

/// Wire format of emitted syslog messages.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Default)]
pub enum SyslogFormat {
    /// The BSD Syslog Protocol.
    #[default]
    Rfc3164,
    /// The Syslog Protocol with structured headers.
    Rfc5424,
}

/// A builder for a wire syslog appender.
#[derive(Debug)]
pub struct SocketSyslogBuilder {
    sender: Sender,
    format: SyslogFormat,
    context: Option<SyslogContext>,
    local_unix: bool,
    timezone: TimeZone,
    layout: Option<Box<dyn Layout>>,
}

impl SocketSyslogBuilder {
    /// Wraps a sender with RFC 3164 formatting and system header fields.
    fn new(sender: impl Into<Sender>) -> Self {
        Self {
            sender: sender.into(),
            format: SyslogFormat::Rfc3164,
            context: None,
            local_unix: false,
            timezone: TimeZone::system(),
            layout: None,
        }
    }

    #[cfg(unix)]
    fn local(sender: impl Into<Sender>) -> Self {
        Self {
            local_unix: true,
            ..Self::new(sender)
        }
    }

    /// Connects a UDP socket to the remote address.
    ///
    /// # Errors
    ///
    /// Returns an error if the socket cannot be established.
    pub fn udp(remote: impl ToSocketAddrs) -> Result<Self, Error> {
        UdpSender::connect(remote)
            .map(Self::new)
            .map_err(make_sender_error)
    }

    /// Binds a UDP socket locally and connects it to the remote address.
    ///
    /// # Errors
    ///
    /// Returns an error if the socket cannot be established.
    pub fn udp_bind(local: impl ToSocketAddrs, remote: impl ToSocketAddrs) -> Result<Self, Error> {
        UdpSender::bind_connect(local, remote)
            .map(Self::new)
            .map_err(make_sender_error)
    }

    /// Wraps a caller-provided connected UDP socket.
    pub fn udp_socket(socket: UdpSocket) -> Self {
        Self::new(UdpSender::from_socket(socket))
    }

    /// Sends IPv4 broadcast datagrams to the given port.
    ///
    /// # Errors
    ///
    /// Returns an error if the socket cannot be established.
    pub fn broadcast(port: u16) -> Result<Self, Error> {
        UdpSender::broadcast(port)
            .map(Self::new)
            .map_err(make_sender_error)
    }

    /// Connects a TCP stream with line-feed framing.
    ///
    /// # Errors
    ///
    /// Returns an error if the socket cannot be established.
    pub fn tcp(addr: impl ToSocketAddrs) -> Result<Self, Error> {
        TcpSender::connect(addr, Framing::LineFeed)
            .map(Self::new)
            .map_err(make_sender_error)
    }

    /// Connects to a local syslog socket, trying datagram delivery first.
    ///
    /// # Errors
    ///
    /// Returns an error if the socket cannot be established.
    #[cfg(unix)]
    pub fn unix(path: impl AsRef<Path>) -> Result<Self, Error> {
        Sender::unix(path)
            .map(Self::local)
            .map_err(make_sender_error)
    }

    /// Connects to a local Unix datagram socket.
    ///
    /// # Errors
    ///
    /// Returns an error if the socket cannot be established.
    #[cfg(unix)]
    pub fn unix_datagram(path: impl AsRef<Path>) -> Result<Self, Error> {
        UnixDatagramSender::connect(path)
            .map(Self::local)
            .map_err(make_sender_error)
    }

    /// Connects to a local Unix stream socket with line-feed framing.
    ///
    /// # Errors
    ///
    /// Returns an error if the socket cannot be established.
    #[cfg(unix)]
    pub fn unix_stream(path: impl AsRef<Path>) -> Result<Self, Error> {
        UnixStreamSender::connect(path, Framing::LineFeed)
            .map(Self::local)
            .map_err(make_sender_error)
    }

    /// Connects a caller-provided TLS stream with RFC 5424 formatting and octet counting.
    ///
    /// # Errors
    ///
    /// Returns the initial TLS connection error.
    pub fn tls<W, F>(connector: F) -> Result<Self, Error>
    where
        W: io::Write + Send + 'static,
        F: FnMut() -> io::Result<W> + Send + 'static,
    {
        StreamSender::tls(connector)
            .map(|sender| Self::new(sender).format(SyslogFormat::Rfc5424))
            .map_err(make_sender_error)
    }

    /// Opens a custom stream and retains its connector for reconnection.
    ///
    /// # Errors
    ///
    /// Returns the initial connection error.
    pub fn stream<W, F>(connector: F, framing: Framing) -> Result<Self, Error>
    where
        W: io::Write + Send + 'static,
        F: FnMut() -> io::Result<W> + Send + 'static,
    {
        StreamSender::connect(connector, framing)
            .map(Self::new)
            .map_err(make_sender_error)
    }

    /// Sets the wire format.
    pub fn format(mut self, format: SyslogFormat) -> Self {
        self.format = format;
        self
    }

    /// Sets the facility and header fields.
    pub fn context(mut self, context: SyslogContext) -> Self {
        self.context = Some(context);
        self
    }

    /// Sets the framing for stream transports.
    pub fn framing(mut self, framing: Framing) -> Self {
        self.sender.set_framing(framing);
        self
    }

    /// Sets the time zone for RFC 3164 timestamps.
    pub fn timezone(mut self, tz: TimeZone) -> Self {
        self.timezone = tz;
        self
    }

    /// Sets the layout used to format the message body.
    pub fn layout(mut self, layout: impl Into<Box<dyn Layout>>) -> Self {
        self.layout = Some(layout.into());
        self
    }

    /// Builds the appender.
    pub fn build(self) -> SocketSyslog {
        SocketSyslog {
            sender: Mutex::new(self.sender),
            format: self.format,
            context: self.context.unwrap_or_else(|| {
                if self.local_unix && self.format == SyslogFormat::Rfc3164 {
                    SyslogContext::from_system().without_hostname()
                } else {
                    SyslogContext::from_system()
                }
            }),
            timezone: self.timezone,
            layout: self.layout,
        }
    }
}

fn make_sender_error(err: io::Error) -> Error {
    Error::new("failed to create syslog sender").with_source(err)
}

/// An appender that sends formatted records to a syslog server.
#[derive(Debug)]
pub struct SocketSyslog {
    sender: Mutex<Sender>,
    format: SyslogFormat,
    context: SyslogContext,
    timezone: TimeZone,
    layout: Option<Box<dyn Layout>>,
}

impl Append for SocketSyslog {
    fn append(&self, record: &Record, diags: &dyn Diagnostic) -> Result<(), Error> {
        let mut msg_buf = Vec::new();
        let text;
        let message = if let Some(layout) = &self.layout {
            layout.format(record, diags, &mut msg_buf)?;
            if self.format == SyslogFormat::Rfc3164 {
                text = String::from_utf8_lossy(&msg_buf);
                text.as_bytes()
            } else {
                msg_buf.as_slice()
            }
        } else if let Some(payload) = record.payload_static() {
            payload.as_bytes()
        } else {
            write!(msg_buf, "{}", record.payload())
                .map_err(|err| Error::new("failed to format syslog message").with_source(err))?;
            msg_buf.as_slice()
        };

        let severity = log_level_to_syslog_severity(record.level());
        let mut wire_buf = Vec::with_capacity(256);
        match self.format {
            SyslogFormat::Rfc3164 => logforth_syslog::format_rfc3164(
                &mut wire_buf,
                &self.context,
                severity,
                record.time(),
                &self.timezone,
                message,
            ),
            SyslogFormat::Rfc5424 => logforth_syslog::format_rfc5424(
                &mut wire_buf,
                &self.context,
                severity,
                record.time(),
                None,
                &[],
                message,
            ),
        }
        .map_err(|err| Error::new("failed to format syslog message").with_source(err))?;
        self.sender
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(&wire_buf)
            .map_err(|err| Error::new("failed to send syslog message").with_source(err))
    }

    fn flush(&self) -> Result<(), Error> {
        self.sender
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .flush()
            .map_err(|err| Error::new("failed to flush syslog writer").with_source(err))
    }
}

impl Drop for SocketSyslog {
    fn drop(&mut self) {
        let sender = self.sender.get_mut().unwrap_or_else(|e| e.into_inner());
        let _ = sender.flush();
    }
}

/// An appender that writes through POSIX `syslog(3)`.
#[cfg(unix)]
#[derive(Debug, Default)]
pub struct PosixSyslog {
    facility: Option<Facility>,
    layout: Option<Box<dyn Layout>>,
}

#[cfg(unix)]
impl PosixSyslog {
    /// Uses the process-default facility and the record payload.
    pub const fn new() -> Self {
        Self {
            facility: None,
            layout: None,
        }
    }

    /// Creates a builder for POSIX syslog delivery.
    pub const fn builder() -> PosixSyslogBuilder {
        PosixSyslogBuilder::new()
    }
}

/// A builder for POSIX syslog delivery.
#[cfg(unix)]
#[derive(Debug, Default)]
pub struct PosixSyslogBuilder {
    appender: PosixSyslog,
}

#[cfg(unix)]
impl PosixSyslogBuilder {
    /// Uses the process-default facility and the record payload.
    pub const fn new() -> Self {
        Self {
            appender: PosixSyslog::new(),
        }
    }

    /// Sets the facility passed to `syslog(3)` for each record.
    pub const fn facility(mut self, facility: Facility) -> Self {
        self.appender.facility = Some(facility);
        self
    }

    /// Sets the layout used to format the message body.
    pub fn layout(mut self, layout: impl Into<Box<dyn Layout>>) -> Self {
        self.appender.layout = Some(layout.into());
        self
    }

    /// Builds the appender.
    pub fn build(self) -> PosixSyslog {
        self.appender
    }
}

#[cfg(unix)]
impl Append for PosixSyslog {
    fn append(&self, record: &Record, diags: &dyn Diagnostic) -> Result<(), Error> {
        let severity = log_level_to_syslog_severity(record.level());
        if let Some(layout) = &self.layout {
            let mut buf = Vec::new();
            layout.format(record, diags, &mut buf)?;
            logforth_syslog::posix::syslog(self.facility, severity, &String::from_utf8_lossy(&buf));
        } else if let Some(payload) = record.payload_static() {
            logforth_syslog::posix::syslog(self.facility, severity, payload);
        } else {
            let mut buf = String::new();
            write!(buf, "{}", record.payload())
                .map_err(|err| Error::new("failed to format syslog message").with_source(err))?;
            logforth_syslog::posix::syslog(self.facility, severity, &buf);
        }
        Ok(())
    }

    fn flush(&self) -> Result<(), Error> {
        Ok(())
    }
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
