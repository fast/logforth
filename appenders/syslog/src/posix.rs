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

use logforth_core::append::Append;
use logforth_core::context::Context;
use logforth_core::error::Error;
use logforth_core::layout::Layout;
use logforth_core::record::Record;
use logforth_syslog::Facility;

use crate::socket::log_level_to_syslog_severity;

/// An appender that writes through POSIX `syslog(3)`.
///
/// [`SocketSyslog`][crate::SocketSyslog] formats RFC 3164 or RFC 5424 headers in Rust using
/// [`Record::time`].
/// This appender passes only the priority and message body to libc's `syslog(3)`. The C library
/// prepends `<PRI>`, the OS timestamp at call time, and the ident and optional `[pid]` configured
/// through [`posix_openlog`][crate::posix_openlog]. When wrapped in `Async`, the header therefore
/// records the time of the `syslog(3)` call.
///
/// Without [`PosixSyslogBuilder::layout`], the body contains only [`Record::message`]. It omits
/// [`Record::key_values`], [`Context`] entries, and source location.
#[derive(Debug, Default)]
pub struct PosixSyslog {
    facility: Option<Facility>,
    layout: Option<Box<dyn Layout>>,
}

impl PosixSyslog {
    /// Uses the process-default facility and the record message.
    pub const fn new() -> Self {
        Self {
            facility: None,
            layout: None,
        }
    }
}

/// A builder for POSIX syslog delivery.
///
/// Defaults to the process-wide facility and the record message as the body. Configure these
/// independently with [`Self::facility`] and [`Self::layout`].
#[derive(Debug, Default)]
pub struct PosixSyslogBuilder {
    appender: PosixSyslog,
}

impl PosixSyslogBuilder {
    /// Uses the process-default facility and the record message.
    pub const fn new() -> Self {
        Self {
            appender: PosixSyslog::new(),
        }
    }

    /// Sets the facility passed to `syslog(3)` for each record.
    ///
    /// When unset, the appender passes no per-call facility override. `syslog(3)` inherits the
    /// default set by [`posix_openlog`][crate::posix_openlog], or [`Facility::User`] (`LOG_USER`)
    /// if `openlog(3)` has not been called.
    ///
    /// [`Facility::Kern`] (`LOG_KERN`) is reserved for kernel messages. Passing it from a user
    /// process leaves the facility unset, so `syslog(3)` falls back to the process default.
    pub const fn facility(mut self, facility: Facility) -> Self {
        self.appender.facility = Some(facility);
        self
    }

    /// Sets the layout used to format the message body.
    ///
    /// The default body contains only [`Record::message`] and is empty when unset.
    ///
    /// Use `JsonLayout::new()` or `LogfmtLayout::new()` for structured fields and source locations.
    /// Use `TextLayout::new().no_timestamp()` to include those fields in uncolored text without
    /// repeating the header timestamp.
    pub fn layout(mut self, layout: impl Layout) -> Self {
        self.appender.layout = Some(Box::new(layout));
        self
    }

    /// Builds the appender.
    pub fn build(self) -> PosixSyslog {
        self.appender
    }
}

impl Append for PosixSyslog {
    fn append(&self, record: &Record, ctx: &dyn Context) -> Result<(), Error> {
        let severity = log_level_to_syslog_severity(record.level());
        if let Some(layout) = &self.layout {
            let mut buf = Vec::new();
            layout.format(record, ctx, &mut buf)?;
            logforth_syslog::posix::syslog(self.facility, severity, &buf);
        } else if let Some(message) = record.message() {
            if let Some(s) = message.as_str() {
                logforth_syslog::posix::syslog(self.facility, severity, s);
            } else {
                let mut buf = String::new();
                write!(buf, "{message}").map_err(|err| {
                    Error::new("failed to format syslog message").with_source(err)
                })?;
                logforth_syslog::posix::syslog(self.facility, severity, &buf);
            }
        } else {
            logforth_syslog::posix::syslog(self.facility, severity, "");
        }
        Ok(())
    }
}
