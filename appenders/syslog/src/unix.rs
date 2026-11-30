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

use std::fmt::Write as _;
use std::path::Path;

use logforth_core::Append;
use logforth_core::Diagnostic;
use logforth_core::Error;
use logforth_core::Layout;
use logforth_core::record::Record;
use logforth_syslog::Facility;
use logforth_syslog::Framing;
use logforth_syslog::Sender;
use logforth_syslog::UnixDatagramSender;
use logforth_syslog::UnixStreamSender;

use crate::SocketSyslogBuilder;
use crate::socket::log_level_to_syslog_severity;
use crate::socket::make_sender_error;

impl SocketSyslogBuilder {
    fn local(sender: impl Into<Sender>) -> Self {
        let mut builder = Self::new(sender);
        builder.local_unix = true;
        builder
    }

    /// Connects to a local syslog socket, trying datagram delivery first.
    ///
    /// # Errors
    ///
    /// Returns an error if the socket cannot be established.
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
    pub fn unix_stream(path: impl AsRef<Path>) -> Result<Self, Error> {
        UnixStreamSender::connect(path, Framing::LineFeed)
            .map(Self::local)
            .map_err(make_sender_error)
    }
}

/// An appender that writes through POSIX `syslog(3)`.
#[derive(Debug, Default)]
pub struct PosixSyslog {
    facility: Option<Facility>,
    layout: Option<Box<dyn Layout>>,
}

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
#[derive(Debug, Default)]
pub struct PosixSyslogBuilder {
    appender: PosixSyslog,
}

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
