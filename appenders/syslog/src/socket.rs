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

use std::io;
use std::io::Write as _;
use std::net::TcpStream;
use std::net::ToSocketAddrs;
use std::net::UdpSocket;
use std::sync::Mutex;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use logforth_core::append::Append;
use logforth_core::diagnostic::Diagnostic;
use logforth_core::error::Error;
use logforth_core::layout::Layout;
use logforth_core::record::Level;
use logforth_core::record::Record;
use logforth_syslog::Framing;
use logforth_syslog::Sender;
use logforth_syslog::Severity;
use logforth_syslog::SyslogContext;
use logforth_syslog::TcpSender;
use logforth_syslog::TcpTlsSender;
use logforth_syslog::UdpSender;
use logforth_syslog::UtcOffset;

const KEY_EVENT_NAME: &str = "event_name";

/// Wire format of emitted syslog messages.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum SyslogFormat {
    /// The BSD Syslog Protocol (RFC 3164), formatting header timestamps in the given time zone.
    Rfc3164(TimeZone),
    /// The Syslog Protocol (RFC 5424) with UTC microsecond timestamps.
    #[default]
    Rfc5424,
}

impl SyslogFormat {
    /// Creates an RFC 3164 format using the system local time zone.
    pub fn rfc3164() -> Self {
        Self::Rfc3164(TimeZone::system())
    }
}

/// A builder for a wire syslog appender.
#[derive(Debug)]
pub struct SocketSyslogBuilder {
    sender: Sender,
    format: SyslogFormat,
    context: Option<SyslogContext>,
    layout: Option<Box<dyn Layout>>,
}

impl SocketSyslogBuilder {
    /// Wraps a sender with RFC 5424 formatting and system header fields.
    fn new(sender: impl Into<Sender>) -> Self {
        Self {
            sender: sender.into(),
            format: SyslogFormat::Rfc5424,
            context: None,
            layout: None,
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

    /// Connects over TCP using RFC 5424 messages and RFC 5425 octet-counting framing.
    ///
    /// The closure wraps each connected [`TcpStream`] in a TLS session and can configure socket
    /// options first. After a send error, the next record reconnects to the resolved
    /// addresses and calls the closure with the new stream.
    ///
    /// # Errors
    ///
    /// Returns an error if address resolution, TCP connection, or the TLS handshake fails.
    ///
    /// # Examples
    ///
    /// With an application-configured rustls client:
    ///
    /// ```rust,ignore
    /// use std::io;
    /// use std::sync::Arc;
    ///
    /// use logforth_append_syslog::{SocketSyslog, SocketSyslogBuilder};
    /// use rustls::pki_types::ServerName;
    /// use rustls::{ClientConfig, ClientConnection, StreamOwned};
    ///
    /// fn connect(config: Arc<ClientConfig>) -> Result<SocketSyslog, Box<dyn std::error::Error>> {
    ///     let name = ServerName::try_from("logs.example.com").map_err(io::Error::other)?;
    ///     Ok(SocketSyslogBuilder::tcp_tls("logs.example.com:6514", move |mut tcp| {
    ///         tcp.set_nodelay(true)?;
    ///         let mut conn = ClientConnection::new(Arc::clone(&config), name.clone())
    ///             .map_err(io::Error::other)?;
    ///         conn.complete_io(&mut tcp)?;
    ///         Ok(StreamOwned::new(conn, tcp))
    ///     })?.build())
    /// }
    /// ```
    ///
    /// With a native-tls connector:
    ///
    /// ```rust,ignore
    /// use std::io;
    ///
    /// use logforth_append_syslog::{SocketSyslog, SocketSyslogBuilder};
    /// use native_tls::TlsConnector;
    ///
    /// fn connect(connector: TlsConnector) -> Result<SocketSyslog, Box<dyn std::error::Error>> {
    ///     Ok(SocketSyslogBuilder::tcp_tls("logs.example.com:6514", move |tcp| {
    ///         connector.connect("logs.example.com", tcp).map_err(io::Error::other)
    ///     })?.build())
    /// }
    /// ```
    pub fn tcp_tls<S, F>(addr: impl ToSocketAddrs, handshake: F) -> Result<Self, Error>
    where
        S: io::Write + Send + 'static,
        F: FnMut(TcpStream) -> io::Result<S> + Send + 'static,
    {
        TcpTlsSender::connect(addr, handshake)
            .map(Self::new)
            .map_err(|err| Error::new("failed to establish TLS syslog connection").with_source(err))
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
        self.sender = self.sender.with_framing(framing);
        self
    }

    /// Sets the layout used to format the message body.
    ///
    /// By default, `MSG` contains only [`Record::payload`]. Key-values,
    /// diagnostics, and source location are omitted.
    pub fn layout(mut self, layout: impl Layout) -> Self {
        self.layout = Some(Box::new(layout));
        self
    }

    /// Builds the appender.
    pub fn build(self) -> SocketSyslog {
        let Self {
            sender,
            format,
            context,
            layout,
        } = self;
        let context = context.unwrap_or_else(|| {
            if is_unix_sender(&sender) && matches!(format, SyslogFormat::Rfc3164(_)) {
                SyslogContext::from_system().without_hostname()
            } else {
                SyslogContext::from_system()
            }
        });
        SocketSyslog {
            sender: Mutex::new(sender),
            format,
            context,
            layout,
        }
    }
}

#[cfg(unix)]
mod unix {
    use std::path::Path;

    use logforth_syslog::UnixDatagramSender;
    use logforth_syslog::UnixStreamSender;

    use super::*;

    impl SocketSyslogBuilder {
        /// Connects to a local syslog socket, trying datagram delivery first.
        /// If the path is a stream socket, it uses NUL framing.
        ///
        /// Defaults to RFC 3164 with system local timestamps.
        ///
        /// # Errors
        ///
        /// Returns an error if the socket cannot be established.
        pub fn unix(path: impl AsRef<Path>) -> Result<Self, Error> {
            Sender::unix(path)
                .map(|sender| Self::new(sender).format(SyslogFormat::rfc3164()))
                .map_err(make_sender_error)
        }

        /// Connects to a local Unix datagram socket.
        ///
        /// Defaults to RFC 3164 with system local timestamps.
        ///
        /// # Errors
        ///
        /// Returns an error if the socket cannot be established.
        pub fn unix_datagram(path: impl AsRef<Path>) -> Result<Self, Error> {
            UnixDatagramSender::connect(path)
                .map(|sender| Self::new(sender).format(SyslogFormat::rfc3164()))
                .map_err(make_sender_error)
        }

        /// Connects to a local Unix stream socket with line-feed framing.
        ///
        /// Defaults to RFC 3164 with system local timestamps.
        ///
        /// # Errors
        ///
        /// Returns an error if the socket cannot be established.
        pub fn unix_stream(path: impl AsRef<Path>) -> Result<Self, Error> {
            UnixStreamSender::connect(path, Framing::LineFeed)
                .map(|sender| Self::new(sender).format(SyslogFormat::rfc3164()))
                .map_err(make_sender_error)
        }
    }
}

#[cfg(unix)]
fn is_unix_sender(sender: &Sender) -> bool {
    matches!(sender, Sender::UnixDatagram(_) | Sender::UnixStream(_))
}

#[cfg(not(unix))]
fn is_unix_sender(_sender: &Sender) -> bool {
    false
}

fn make_sender_error(err: io::Error) -> Error {
    Error::new("failed to open syslog socket").with_source(err)
}

/// An appender that sends formatted records to a syslog server.
#[derive(Debug)]
pub struct SocketSyslog {
    sender: Mutex<Sender>,
    format: SyslogFormat,
    context: SyslogContext,
    layout: Option<Box<dyn Layout>>,
}

impl Append for SocketSyslog {
    fn append(&self, record: &Record, diags: &dyn Diagnostic) -> Result<(), Error> {
        let mut msg_buf = Vec::new();
        let text;
        let message = if let Some(layout) = &self.layout {
            layout.format(record, diags, &mut msg_buf)?;
            if matches!(self.format, SyslogFormat::Rfc3164(_)) {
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
        match &self.format {
            SyslogFormat::Rfc3164(timezone) => {
                let time = record.time();
                let ts = Timestamp::try_from(time).map_err(|err| {
                    Error::new("failed to format syslog message").with_source(err)
                })?;
                let offset = UtcOffset::from_seconds(timezone.to_offset(ts).seconds())
                    .ok_or_else(|| Error::new("syslog timezone offset out of range"))?;
                logforth_syslog::format_rfc3164(
                    &mut wire_buf,
                    &self.context,
                    severity,
                    time,
                    offset,
                    message,
                )
            }
            SyslogFormat::Rfc5424 => logforth_syslog::format_rfc5424(
                &mut wire_buf,
                &self.context,
                severity,
                record.time(),
                record
                    .key_values()
                    .get(KEY_EVENT_NAME)
                    .and_then(|v| v.to_str()),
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
}

// @see https://opentelemetry.io/docs/specs/otel/logs/data-model-appendix/#appendix-b-severitynumber-example-mappings
pub(crate) fn log_level_to_syslog_severity(level: Level) -> Severity {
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
