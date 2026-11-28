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

//! A logfmt layout for formatting log records.

#![cfg_attr(docsrs, feature(doc_cfg))]
#![deny(missing_docs)]

pub extern crate jiff;

use std::borrow::Cow;
use std::io::Write;

use jiff::Timestamp;
use jiff::fmt::temporal::DateTimePrinter;
use jiff::tz::TimeZone;
use logforth_core::Diagnostic;
use logforth_core::Error;
use logforth_core::kv::DisplayValue;
use logforth_core::kv::KeyView;
use logforth_core::kv::ValueView;
use logforth_core::layout::Layout;
use logforth_core::record::Record;

/// Fractional-second precision for formatted RFC 3339 timestamps.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TimestampPrecision {
    /// Whole seconds (`0` fractional digits, e.g. `2024-08-11T22:44:57+08:00`).
    Seconds,
    /// Milliseconds (`3` fractional digits, e.g. `2024-08-11T22:44:57.172+08:00`).
    Millis,
    /// Microseconds (`6` fractional digits, e.g. `2024-08-11T22:44:57.172105+08:00`).
    #[default]
    Micros,
    /// Nanoseconds (`9` fractional digits, e.g. `2024-08-11T22:44:57.172105000+08:00`).
    Nanos,
}

impl TimestampPrecision {
    const fn digits(self) -> u8 {
        match self {
            Self::Seconds => 0,
            Self::Millis => 3,
            Self::Micros => 6,
            Self::Nanos => 9,
        }
    }
}

#[derive(Debug, Clone)]
enum TimestampZone {
    Offset(TimeZone),
    Utc,
}

/// A logfmt layout for formatting log records.
///
/// Output format:
///
/// ```text
/// timestamp=2025-03-31T21:04:28.986032+08:00 level=TRACE module=rs_log position=main.rs:22 message="Hello trace!"
/// timestamp=2025-03-31T21:04:28.991233+08:00 level=DEBUG module=rs_log position=main.rs:23 message="Hello debug!"
/// timestamp=2025-03-31T21:04:28.991239+08:00 level=INFO module=rs_log position=main.rs:24 message="Hello info!"
/// timestamp=2025-03-31T21:04:28.991273+08:00 level=WARN module=rs_log position=main.rs:25 message="Hello warn!"
/// timestamp=2025-03-31T21:04:28.991277+08:00 level=ERROR module=rs_log position=main.rs:26 message="Hello err!"
/// ```
///
/// # Examples
///
/// ```
/// use logforth_layout_logfmt::LogfmtLayout;
///
/// let layout = LogfmtLayout::new();
/// ```
#[derive(Debug, Clone)]
pub struct LogfmtLayout {
    zone: TimestampZone,
    precision: TimestampPrecision,
}

impl Default for LogfmtLayout {
    fn default() -> Self {
        Self::new()
    }
}

impl LogfmtLayout {
    /// Creates a new [`LogfmtLayout`] using the system timezone and microsecond timestamp
    /// precision.
    pub fn new() -> Self {
        Self {
            zone: TimestampZone::Offset(TimeZone::system()),
            precision: TimestampPrecision::default(),
        }
    }

    /// Formats record timestamps with the numeric offset of `tz` (`+HH:MM`, or `+00:00` for
    /// [`TimeZone::UTC`]).
    ///
    /// Defaults to [`TimeZone::system`]. Overrides any prior call to [`LogfmtLayout::utc`].
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_layout_logfmt::LogfmtLayout;
    /// use logforth_layout_logfmt::jiff::tz::TimeZone;
    ///
    /// let layout = LogfmtLayout::new().timezone(TimeZone::UTC);
    /// ```
    pub fn timezone(mut self, tz: TimeZone) -> Self {
        self.zone = TimestampZone::Offset(tz);
        self
    }

    /// Formats record timestamps in UTC with the `Z` (Zulu) suffix instead of a numeric offset.
    ///
    /// Overrides any prior call to [`LogfmtLayout::timezone`].
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_layout_logfmt::LogfmtLayout;
    ///
    /// let layout = LogfmtLayout::new().utc();
    /// ```
    pub fn utc(mut self) -> Self {
        self.zone = TimestampZone::Utc;
        self
    }

    /// Sets the fractional-second precision for formatted timestamps.
    ///
    /// Defaults to [`TimestampPrecision::Micros`].
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_layout_logfmt::LogfmtLayout;
    /// use logforth_layout_logfmt::TimestampPrecision;
    ///
    /// let layout = LogfmtLayout::new().timestamp_precision(TimestampPrecision::Millis);
    /// ```
    pub fn timestamp_precision(mut self, precision: TimestampPrecision) -> Self {
        self.precision = precision;
        self
    }

    fn write_timestamp(&self, ts: Timestamp, buf: &mut Vec<u8>) {
        let printer = DateTimePrinter::new().precision(Some(self.precision.digits()));
        match &self.zone {
            TimestampZone::Offset(tz) => {
                printer
                    .print_timestamp_with_offset(&ts, tz.to_offset(ts), buf)
                    .unwrap();
            }
            TimestampZone::Utc => {
                printer.print_timestamp(&ts, buf).unwrap();
            }
        }
    }
}

// The encode logic is copied from https://github.com/go-logfmt/logfmt/blob/76262ea7/encode.go.
fn write_kv(buf: &mut Vec<u8>, key: &str, value: ValueView) -> Result<(), Error> {
    let is_special = |c: char| c.is_control() || matches!(c, ' ' | '=' | '"');

    if key.chars().any(is_special) {
        return Err(Error::new(format!("key contains special chars: {key}")));
    }

    let value = match value.to_str() {
        Some(s) => Cow::Borrowed(s),
        None => Cow::Owned(value.to_string()),
    };

    if value.chars().any(is_special) {
        write!(buf, " {key}=\"{}\"", value.escape_debug())
    } else {
        write!(buf, " {key}={value}")
    }
    .map_err(|err| Error::new("failed to format key-value pair").with_source(err))
}

impl Layout for LogfmtLayout {
    fn format(
        &self,
        record: &Record,
        diags: &dyn Diagnostic,
        buf: &mut Vec<u8>,
    ) -> Result<(), Error> {
        let ts = Timestamp::try_from(record.time())
            .map_err(|err| Error::new("invalid record timestamp").with_source(err))?;
        buf.extend_from_slice(b"timestamp=");
        self.write_timestamp(ts, buf);

        let level = record.level();
        let module = record.module_path().unwrap_or_default();
        let file = record.filename().unwrap_or_default();
        let line = record.line().unwrap_or_default();
        let payload = record.payload();
        let message = match record.payload_static() {
            Some(msg) => ValueView::StaticStr(msg),
            None => ValueView::Display(DisplayValue::new(&payload)),
        };

        write_kv(buf, "level", ValueView::StaticStr(level.name()))?;
        write_kv(buf, "module", ValueView::BorrowedStr(module))?;
        write_kv(
            buf,
            "position",
            ValueView::Display(DisplayValue::new(&format_args!("{file}:{line}"))),
        )?;
        write_kv(buf, "message", message)?;

        let mut visit = |key: KeyView, value: ValueView| write_kv(buf, key.as_str(), value);
        record.key_values().visit(&mut visit)?;
        diags.visit(&mut visit)
    }
}
