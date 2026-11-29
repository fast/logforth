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

//! [`Syslog`] formats log records as [RFC 3164] (default) or [RFC 5424] syslog messages and sends
//! them over UDP, TCP, TLS (`rustls` or `native-tls` Cargo feature), or Unix domain sockets
//! (`cfg(unix)`) configured via [`SyslogBuilder`]. [`fasyslog`] is re-exported at the crate root.
//!
//! [RFC 3164]: https://datatracker.ietf.org/doc/html/rfc3164
//! [RFC 5424]: https://datatracker.ietf.org/doc/html/rfc5424
//!
//! # Transports and framing
//!
//! Datagram transports (`udp*`, `broadcast*`, `unix_datagram`) send one unbuffered packet per
//! record.
//!
//! Stream transports (`tcp*`, `rustls*`, `native_tls*`, `unix_stream`) append `\r\n` after each
//! message and buffer writes in user space. When storing a logger in a `static`, call
//! [`Logger::flush`](logforth_core::Logger::flush) before process exit. `Drop` also flushes pending
//! writes.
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
//! Without [`SyslogBuilder::layout`], the `MSG` body contains only [`Record::payload`]. Configure a
//! [`Layout`] such as logfmt or JSON to serialize [`Record::key_values`] and [`Diagnostic`] entries
//! into `MSG`. In [`SyslogFormat::RFC5424`], `MSGID` and `STRUCTURED-DATA` are emitted as `-`.
//!
//! # Examples
//!
//! ```
//! use std::net::UdpSocket;
//!
//! use logforth_append_syslog::SyslogBuilder;
//!
//! let server = UdpSocket::bind("127.0.0.1:0")?;
//! let append = SyslogBuilder::udp("127.0.0.1:0", server.local_addr()?)?.build();
//! let logger = logforth_core::builder()
//!     .dispatch(|d| d.append(append))
//!     .build();
//! logforth_core::info!(logger, "server started");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use std::fmt;
use std::io::Write;
use std::sync::Mutex;
use std::sync::MutexGuard;

use fasyslog::SDElement;
use fasyslog::format::SyslogContext;
use fasyslog::sender::SyslogSender;
use logforth_core::Append;
use logforth_core::Diagnostic;
use logforth_core::Error;
use logforth_core::Layout;
use logforth_core::record::Level;
use logforth_core::record::Record;

/// Re-exported `fasyslog` crate providing `Facility`, `Severity`, `SyslogContext`, and
/// `SyslogSender`.
pub extern crate fasyslog;

/// Wire format of emitted syslog messages.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Default)]
pub enum SyslogFormat {
    /// The BSD Syslog Protocol ([RFC 3164]).
    ///
    /// [RFC 3164]: https://datatracker.ietf.org/doc/html/rfc3164
    #[default]
    RFC3164,
    /// The Syslog Protocol ([RFC 5424]).
    ///
    /// [RFC 5424]: https://datatracker.ietf.org/doc/html/rfc5424
    RFC5424,
}

/// A builder to configure and create a [`Syslog`] appender.
#[derive(Debug)]
pub struct SyslogBuilder {
    sender: SyslogSender,
    formatter: SyslogFormatter,
}

impl SyslogBuilder {
    /// Creates a new [`SyslogBuilder`] wrapping a preconfigured [`SyslogSender`].
    pub fn new(sender: SyslogSender) -> Self {
        Self {
            sender,
            formatter: SyslogFormatter {
                format: SyslogFormat::RFC3164,
                context: SyslogContext::default(),
                layout: None,
            },
        }
    }

    /// Builds the [`Syslog`] appender.
    pub fn build(self) -> Syslog {
        let SyslogBuilder { sender, formatter } = self;
        Syslog::new(sender, formatter)
    }

    /// Sets the syslog wire format (defaults to [`SyslogFormat::RFC3164`]).
    pub fn format(mut self, format: SyslogFormat) -> Self {
        self.formatter.format = format;
        self
    }

    /// Sets the syslog header context (facility, hostname, appname, and procid).
    pub fn context(mut self, context: SyslogContext) -> Self {
        self.formatter.context = context;
        self
    }

    /// Sets the [`Layout`] used to format the syslog `MSG` body.
    ///
    /// Without a layout, `MSG` contains only [`Record::payload`].
    pub fn layout(mut self, layout: impl Into<Box<dyn Layout>>) -> Self {
        self.formatter.layout = Some(layout.into());
        self
    }

    /// Creates a TCP syslog builder connected to `127.0.0.1:601` (the well-known port in [RFC 3195
    /// §9.2]).
    ///
    /// [RFC 3195 §9.2]: https://datatracker.ietf.org/doc/html/rfc3195#section-9.2
    pub fn tcp_well_known() -> Result<SyslogBuilder, Error> {
        fasyslog::sender::tcp_well_known()
            .map(SyslogSender::Tcp)
            .map(Self::new)
            .map_err(make_sender_error)
    }

    /// Creates a TCP syslog builder connected to `addr`.
    pub fn tcp<A: std::net::ToSocketAddrs>(addr: A) -> Result<SyslogBuilder, Error> {
        fasyslog::sender::tcp(addr)
            .map(SyslogSender::Tcp)
            .map(Self::new)
            .map_err(make_sender_error)
    }

    /// Creates a UDP syslog builder bound to `0.0.0.0:0` and sending to `127.0.0.1:514` (the
    /// well-known port in [RFC 5426 §3.3]).
    ///
    /// [RFC 5426 §3.3]: https://datatracker.ietf.org/doc/html/rfc5426#section-3.3
    pub fn udp_well_known() -> Result<SyslogBuilder, Error> {
        fasyslog::sender::udp_well_known()
            .map(SyslogSender::Udp)
            .map(Self::new)
            .map_err(make_sender_error)
    }

    /// Creates a UDP syslog builder bound to `local` and sending to `remote`.
    pub fn udp<L: std::net::ToSocketAddrs, R: std::net::ToSocketAddrs>(
        local: L,
        remote: R,
    ) -> Result<SyslogBuilder, Error> {
        fasyslog::sender::udp(local, remote)
            .map(SyslogSender::Udp)
            .map(Self::new)
            .map_err(make_sender_error)
    }

    /// Creates a UDP broadcast syslog builder bound to `0.0.0.0:0` and sending to
    /// `255.255.255.255:514` (the well-known port in [RFC 5426 §3.3]).
    ///
    /// [RFC 5426 §3.3]: https://datatracker.ietf.org/doc/html/rfc5426#section-3.3
    pub fn broadcast_well_known() -> Result<SyslogBuilder, Error> {
        fasyslog::sender::broadcast_well_known()
            .map(SyslogSender::Udp)
            .map(Self::new)
            .map_err(make_sender_error)
    }

    /// Creates a UDP broadcast syslog builder bound to `0.0.0.0:0` and sending to
    /// `255.255.255.255:{port}`.
    pub fn broadcast(port: u16) -> Result<SyslogBuilder, Error> {
        fasyslog::sender::broadcast(port)
            .map(SyslogSender::Udp)
            .map(Self::new)
            .map_err(make_sender_error)
    }
}

fn make_sender_error(err: std::io::Error) -> Error {
    Error::new("failed to create syslog sender").with_source(err)
}

#[cfg(feature = "rustls")]
mod rustls_ext {
    use std::net::ToSocketAddrs;
    use std::sync::Arc;

    use fasyslog::sender::SyslogSender;
    use fasyslog::sender::rustls::ClientConfig;
    use logforth_core::Error;

    use crate::SyslogBuilder;
    use crate::make_sender_error;

    impl SyslogBuilder {
        /// Creates a `rustls` TLS syslog builder connected to `{domain}:6514` (the well-known port
        /// in [RFC 5425 §4.1]) using platform root certificates.
        ///
        /// [RFC 5425 §4.1]: https://datatracker.ietf.org/doc/html/rfc5425#section-4.1
        pub fn rustls_well_known<S: Into<String>>(domain: S) -> Result<SyslogBuilder, Error> {
            fasyslog::sender::rustls_well_known(domain)
                .map(Box::new)
                .map(SyslogSender::RustlsSender)
                .map(Self::new)
                .map_err(make_sender_error)
        }

        /// Creates a `rustls` TLS syslog builder connected to `addr` (validating server name
        /// `domain`) using platform root certificates.
        pub fn rustls<A: ToSocketAddrs, S: Into<String>>(
            addr: A,
            domain: S,
        ) -> Result<SyslogBuilder, Error> {
            fasyslog::sender::rustls(addr, domain)
                .map(Box::new)
                .map(SyslogSender::RustlsSender)
                .map(Self::new)
                .map_err(make_sender_error)
        }

        /// Creates a `rustls` TLS syslog builder connected to `addr` (validating server name
        /// `domain`) with a custom [`ClientConfig`].
        pub fn rustls_with<A: ToSocketAddrs, S: Into<String>>(
            addr: A,
            domain: S,
            config: Arc<ClientConfig>,
        ) -> Result<SyslogBuilder, Error> {
            fasyslog::sender::rustls_with(addr, domain, config)
                .map(Box::new)
                .map(SyslogSender::RustlsSender)
                .map(Self::new)
                .map_err(make_sender_error)
        }
    }
}

#[cfg(feature = "native-tls")]
mod native_tls_ext {
    use std::net::ToSocketAddrs;

    use fasyslog::sender::SyslogSender;
    use fasyslog::sender::native_tls::TlsConnectorBuilder;
    use logforth_core::Error;

    use crate::SyslogBuilder;
    use crate::make_sender_error;

    impl SyslogBuilder {
        /// Creates a `native-tls` TLS syslog builder connected to `{domain}:6514` (the well-known
        /// port in [RFC 5425 §4.1]) using default TLS settings.
        ///
        /// [RFC 5425 §4.1]: https://datatracker.ietf.org/doc/html/rfc5425#section-4.1
        pub fn native_tls_well_known<S: AsRef<str>>(domain: S) -> Result<SyslogBuilder, Error> {
            fasyslog::sender::native_tls_well_known(domain)
                .map(SyslogSender::NativeTlsSender)
                .map(Self::new)
                .map_err(make_sender_error)
        }

        /// Creates a `native-tls` TLS syslog builder connected to `addr` (validating server name
        /// `domain`) using default TLS settings.
        pub fn native_tls<A: ToSocketAddrs, S: AsRef<str>>(
            addr: A,
            domain: S,
        ) -> Result<SyslogBuilder, Error> {
            fasyslog::sender::native_tls(addr, domain)
                .map(SyslogSender::NativeTlsSender)
                .map(Self::new)
                .map_err(make_sender_error)
        }

        /// Creates a `native-tls` TLS syslog builder connected to `addr` (validating server name
        /// `domain`) with a custom [`TlsConnectorBuilder`].
        pub fn native_tls_with<A: ToSocketAddrs, S: AsRef<str>>(
            addr: A,
            domain: S,
            builder: TlsConnectorBuilder,
        ) -> Result<SyslogBuilder, Error> {
            fasyslog::sender::native_tls_with(addr, domain, builder)
                .map(SyslogSender::NativeTlsSender)
                .map(Self::new)
                .map_err(make_sender_error)
        }
    }
}

#[cfg(unix)]
mod unix_ext {
    use fasyslog::sender::SyslogSender;
    use logforth_core::Error;

    use crate::SyslogBuilder;
    use crate::make_sender_error;

    impl SyslogBuilder {
        /// Creates a Unix stream syslog builder connected to `path`.
        pub fn unix_stream(path: impl AsRef<std::path::Path>) -> Result<SyslogBuilder, Error> {
            fasyslog::sender::unix_stream(path)
                .map(SyslogSender::UnixStream)
                .map(Self::new)
                .map_err(make_sender_error)
        }

        /// Creates a Unix datagram syslog builder connected to `path`.
        pub fn unix_datagram(path: impl AsRef<std::path::Path>) -> Result<SyslogBuilder, Error> {
            fasyslog::sender::unix_datagram(path)
                .map(SyslogSender::UnixDatagram)
                .map(Self::new)
                .map_err(make_sender_error)
        }

        /// Creates a Unix syslog builder connected to `path`, probing datagram first and falling
        /// back to stream on socket-type mismatch (`EPROTOTYPE`).
        pub fn unix(path: impl AsRef<std::path::Path>) -> Result<SyslogBuilder, Error> {
            fasyslog::sender::unix(path)
                .map(Self::new)
                .map_err(make_sender_error)
        }
    }
}

/// An appender that formats and sends log records to a syslog server.
///
/// See the [crate documentation](self) for usage examples.
#[derive(Debug)]
pub struct Syslog {
    sender: Mutex<SyslogSender>,
    formatter: SyslogFormatter,
}

impl Syslog {
    /// Creates a new [`Syslog`] appender.
    fn new(sender: SyslogSender, formatter: SyslogFormatter) -> Self {
        let sender = Mutex::new(sender);
        Self { sender, formatter }
    }

    fn sender(&self) -> MutexGuard<'_, SyslogSender> {
        self.sender.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Append for Syslog {
    fn append(&self, record: &Record, diags: &dyn Diagnostic) -> Result<(), Error> {
        let message = self.formatter.format_message(record, diags)?;
        let mut sender = self.sender();
        sender
            .send_formatted(&message)
            .map_err(|err| Error::new("failed to send syslog message").with_source(err))?;
        Ok(())
    }

    fn flush(&self) -> Result<(), Error> {
        let mut sender = self.sender();
        sender
            .flush()
            .map_err(|err| Error::new("failed to flush syslog writer").with_source(err))?;
        Ok(())
    }
}

impl Drop for Syslog {
    fn drop(&mut self) {
        let sender = self.sender.get_mut().unwrap_or_else(|e| e.into_inner());
        let _ = sender.flush();
    }
}

#[derive(Debug)]
struct SyslogFormatter {
    format: SyslogFormat,
    context: SyslogContext,
    layout: Option<Box<dyn Layout>>,
}

// @see https://opentelemetry.io/docs/specs/otel/logs/data-model-appendix/#appendix-b-severitynumber-example-mappings
fn log_level_to_syslog_severity(level: Level) -> fasyslog::Severity {
    match level {
        Level::Fatal | Level::Fatal2 | Level::Fatal3 | Level::Fatal4 => {
            fasyslog::Severity::EMERGENCY
        }
        Level::Error3 | Level::Error4 => fasyslog::Severity::ALERT,
        Level::Error2 => fasyslog::Severity::CRITICAL,
        Level::Error => fasyslog::Severity::ERROR,
        Level::Warn | Level::Warn2 | Level::Warn3 | Level::Warn4 => fasyslog::Severity::WARNING,
        Level::Info2 | Level::Info3 | Level::Info4 => fasyslog::Severity::NOTICE,
        Level::Info => fasyslog::Severity::INFORMATIONAL,
        Level::Debug
        | Level::Debug2
        | Level::Debug3
        | Level::Debug4
        | Level::Trace
        | Level::Trace2
        | Level::Trace3
        | Level::Trace4 => fasyslog::Severity::DEBUG,
    }
}

impl SyslogFormatter {
    fn write_formatted(
        &self,
        severity: fasyslog::Severity,
        body: impl fmt::Display,
    ) -> Result<Vec<u8>, Error> {
        let mut buf = Vec::with_capacity(128);
        match self.format {
            SyslogFormat::RFC3164 => {
                write!(buf, "{}", self.context.format_rfc3164(severity, Some(body)))
            }
            SyslogFormat::RFC5424 => {
                const EMPTY_MSGID: Option<&str> = None;
                const EMPTY_STRUCTURED_DATA: Vec<SDElement> = Vec::new();
                write!(
                    buf,
                    "{}",
                    self.context.format_rfc5424(
                        severity,
                        EMPTY_MSGID,
                        EMPTY_STRUCTURED_DATA,
                        Some(body),
                    )
                )
            }
        }
        .map_err(|err| Error::new("failed to format syslog message").with_source(err))?;
        Ok(buf)
    }

    fn format_message(&self, record: &Record, diags: &dyn Diagnostic) -> Result<Vec<u8>, Error> {
        let severity = log_level_to_syslog_severity(record.level());
        match self.layout {
            None => {
                if let Some(payload) = record.payload_static() {
                    self.write_formatted(severity, payload)
                } else {
                    self.write_formatted(severity, record.payload())
                }
            }
            Some(ref layout) => {
                let mut message = Vec::with_capacity(128);
                layout.format(record, diags, &mut message)?;
                match std::str::from_utf8(&message) {
                    Ok(s) => self.write_formatted(severity, s),
                    Err(_) => self.write_formatted(severity, String::from_utf8_lossy(&message)),
                }
            }
        }
    }
}
