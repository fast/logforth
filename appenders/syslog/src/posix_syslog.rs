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

use logforth_core::Append;
use logforth_core::Diagnostic;
use logforth_core::Error;
use logforth_core::Layout;
use logforth_core::record::Record;
use logforth_syslog::Facility;

use crate::socket::log_level_to_syslog_severity;

/// An appender that writes through POSIX `syslog(3)`.
///
/// [`crate::SocketSyslog`] formats RFC 3164 or RFC 5424 headers in Rust using
/// [`Record::time`](logforth_core::record::Record::time). This appender passes only the priority
/// and message body to libc's `syslog(3)`. The C library prepends `<PRI>`, the OS timestamp at
/// call time, and the ident and optional `[pid]` configured through [`crate::posix::openlog`].
/// With buffered async dispatch, the header therefore records the time of the `syslog(3)` call.
///
/// Without [`PosixSyslogBuilder::layout`], the body contains only
/// [`Record::payload`](logforth_core::record::Record::payload). It omits
/// [`Record::key_values`](logforth_core::record::Record::key_values), [`Diagnostic`] entries,
/// and source location.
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
///
/// Defaults to the process-wide facility and a payload-only message body. Configure these
/// independently with [`Self::facility`] and [`Self::layout`].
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
    ///
    /// When unset, the appender passes no per-call facility override. `syslog(3)` inherits the
    /// default set by [`crate::posix::openlog`], or [`Facility::User`] (`LOG_USER`) if
    /// `openlog(3)` has not been called.
    pub const fn facility(mut self, facility: Facility) -> Self {
        self.appender.facility = Some(facility);
        self
    }

    /// Sets the layout used to format the message body.
    ///
    /// The default body contains only [`Record::payload`](logforth_core::record::Record::payload).
    /// Use `JsonLayout::new()` or `LogfmtLayout::new()` for structured fields and source locations.
    /// Use `TextLayout::new().no_timestamp().no_color()` to include those fields in text without
    /// repeating the header timestamp or emitting ANSI color escapes.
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
