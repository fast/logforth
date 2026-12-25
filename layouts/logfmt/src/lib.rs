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

//! Single-line [`logfmt`](https://brandur.org/logfmt) (`key=value`) layout for formatting log
//! records.
//!
//! [`LogfmtLayout`] implements [`Layout`] by rendering each [`Record`] as space-separated
//! `key=value` pairs on a single line:
//! - `timestamp`: an RFC 3339 timestamp with configurable fractional-second
//!   [`LogfmtLayout::precision`] and timezone offset or UTC `Z` suffix;
//! - `level`: the severity name (`TRACE`..=`FATAL4`);
//! - `module`: [`Record::module_path`] (omitted when unset);
//! - `position`: `{filename}:{line}:{column}` from [`Record::filename`], [`Record::line`], and
//!   [`Record::column`], defaulting an unset line or column to `0` (omitted when the filename is
//!   unset);
//! - `message`: [`Record::message`], omitted when `None`;
//! - [`Context`] entries and [`Record::attributes`].
//!
//! [`jiff`] is re-exported at the crate root so callers can configure [`TimeZone`] without adding a
//! separate dependency.
//!
//! # Examples
//!
//! ```
//! use logforth_core::LoggerBuilder;
//! use logforth_core::append::Testing;
//! use logforth_core::kv::Key;
//! use logforth_core::kv::Value;
//! use logforth_core::record::Level;
//! use logforth_core::record::Message;
//! use logforth_core::record::RecordBuilder;
//! use logforth_layout_logfmt::LogfmtLayout;
//!
//! let layout = LogfmtLayout::new().utc();
//! let logger = LoggerBuilder::new()
//!     .append(Testing::new().layout(layout))
//!     .build();
//!
//! let attrs = [(Key::new("port"), Value::u64(8080))];
//! let record = RecordBuilder::now()
//!     .level(Level::Info)
//!     .attributes(&attrs)
//!     .message(Message::new("server started"))
//!     .build();
//! logger.log(&record);
//! ```

pub extern crate jiff;

use jiff::Timestamp;
use jiff::fmt::temporal::DateTimePrinter;
use jiff::tz::TimeZone;
use logforth_core::context::Context;
use logforth_core::error::Error;
use logforth_core::kv::Key;
use logforth_core::kv::Value;
use logforth_core::kv::ValueView;
use logforth_core::layout::Layout;
use logforth_core::record::Record;
use logforth_logfmt::EncodeError;
use logforth_logfmt::EncodeErrorKind;
use logforth_logfmt::Encoder;

/// A [`Layout`] that formats log records as single-line [`logfmt`](https://brandur.org/logfmt)
/// `key=value` pairs.
///
/// Output format:
///
/// ```text
/// timestamp=2025-03-31T21:04:28.986032+08:00 level=TRACE module=rs_log position=main.rs:22:5 message="Hello trace!"
/// timestamp=2025-03-31T21:04:28.991233+08:00 level=DEBUG module=rs_log position=main.rs:23:5 message="Hello debug!"
/// timestamp=2025-03-31T21:04:28.991239+08:00 level=INFO module=rs_log position=main.rs:24:5 message="Hello info!"
/// timestamp=2025-03-31T21:04:28.991273+08:00 level=WARN module=rs_log position=main.rs:25:5 message="Hello warn!"
/// timestamp=2025-03-31T21:04:28.991277+08:00 level=ERROR module=rs_log position=main.rs:26:5 message="Hello err!"
/// ```
///
/// # Encoding
///
/// Keys and values are encoded following [`go-logfmt/logfmt`](https://github.com/go-logfmt/logfmt)
/// conventions:
/// - Keys strip whitespace, `'='`, `'"'`, and control characters. Keys that are empty after
///   stripping return an [`Error`].
/// - [`ValueView::None`] renders as `null`, while the literal string `"null"` is quoted as
///   `"null"`.
/// - Formatted values containing whitespace, `'='`, `'"'`, or control characters are enclosed in
///   double quotes with `\"`, `\\`, `\n`, `\r`, `\t`, and `\u00XX` escapes. Other values are
///   emitted unquoted except for the literal string `"null"`.
/// - `module` and `position` are omitted automatically when unset on [`Record`].
///
/// # Field order and repeated keys
///
/// The layout writes the built-in fields first, then [`Context`] entries in visit order,
/// then [`Record::attributes`] in insertion order. It emits every pair, including repeated
/// keys. For example, a context field `tenant=default` and an attribute `tenant=acme` produce
/// `tenant=default tenant=acme`.
///
/// Handling of repeated keys is implementation-dependent. Logforth's
/// [`Decoder`][logforth_logfmt::Decoder] yields both pairs in order. Other readers may keep
/// only the first or last value.
///
/// Choose keys that stay distinct after encoding and avoid the built-in names `timestamp`,
/// `level`, `module`, `position`, and `message`. For example, `le vel` encodes as `level`.
/// Use a custom [`Layout`] if the output must contain unique keys.
///
/// # Timestamps
///
/// [`LogfmtLayout::precision`] defaults to `6` for microseconds, and [`LogfmtLayout::timezone`]
/// defaults to [`TimeZone::system`]. Use [`LogfmtLayout::utc`] for UTC timestamps.
///
/// # Errors
///
/// [`Layout::format`] returns an [`Error`] if [`Record::time`] falls outside [`jiff::Timestamp`]'s
/// representable range, if a structured key is empty after stripping invalid characters, if a
/// structured value's formatting implementation fails, or if visiting [`Record::attributes`] or
/// [`Context`] returns an error.
///
/// # Examples
///
/// ```
/// use logforth_layout_logfmt::LogfmtLayout;
///
/// let layout = LogfmtLayout::new().utc();
/// ```
#[derive(Debug, Clone)]
pub struct LogfmtLayout {
    precision: u8,
    timezone: Option<TimeZone>,
}

impl Default for LogfmtLayout {
    fn default() -> Self {
        Self::new()
    }
}

impl LogfmtLayout {
    /// Creates a new [`LogfmtLayout`] using microsecond timestamp precision and the system
    /// timezone.
    pub fn new() -> Self {
        Self {
            precision: 6,
            timezone: Some(TimeZone::system()),
        }
    }

    /// Sets the number of fractional-second digits for formatted timestamps.
    ///
    /// Defaults to `6` for microseconds. Use `0` to omit the fractional component, `3` for
    /// milliseconds, or `9` for nanoseconds. Values greater than `9` are clamped to `9`.
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_layout_logfmt::LogfmtLayout;
    ///
    /// let layout = LogfmtLayout::new().precision(3);
    /// ```
    pub fn precision(mut self, precision: u8) -> Self {
        self.precision = precision;
        self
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
        self.timezone = Some(tz);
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
        self.timezone = None;
        self
    }
}

impl Layout for LogfmtLayout {
    fn format(&self, record: &Record, ctx: &dyn Context, buf: &mut Vec<u8>) -> Result<(), Error> {
        let ts = Timestamp::try_from(record.time())
            .map_err(|err| Error::new("invalid record timestamp").with_source(err))?;
        buf.extend_from_slice(b"timestamp=");
        let printer = DateTimePrinter::new().precision(Some(self.precision));
        match &self.timezone {
            Some(tz) => printer.print_timestamp_with_offset(&ts, tz.to_offset(ts), &mut *buf),
            None => printer.print_timestamp(&ts, &mut *buf),
        }
        .map_err(|err| Error::new("failed to format record timestamp").with_source(err))?;
        buf.push(b' ');

        let mut enc = Encoder::new(buf);
        enc.encode_str("level", record.level().name())
            .map_err(|err| encode_error("level", err))?;

        if let Some(module) = record.module_path() {
            enc.encode_str("module", module)
                .map_err(|err| encode_error("module", err))?;
        }

        if let Some(file) = record.filename() {
            let line = record.line().unwrap_or_default();
            let column = record.column().unwrap_or_default();
            enc.encode("position", format_args!("{file}:{line}:{column}"))
                .map_err(|err| encode_error("position", err))?;
        }

        if let Some(message) = record.message() {
            match message.as_str() {
                Some(msg) => enc
                    .encode_str("message", msg)
                    .map_err(|err| encode_error("message", err))?,
                None => enc.encode("message", message).map_err(|err| {
                    Error::new("failed to format record message").with_source(err)
                })?,
            }
        }

        let mut visit = |key: Key, value: Value| encode_kv(&mut enc, key.as_str(), value);
        ctx.visit(&mut visit)?;
        record.attributes().visit(&mut visit)
    }
}

fn encode_error(key: &str, err: EncodeError) -> Error {
    match err.kind() {
        EncodeErrorKind::InvalidKey => Error::new(format!("invalid key {key:?}")).with_source(err),
        _ => Error::new(format!("failed to format value of key {key:?}")).with_source(err),
    }
}

fn encode_kv(enc: &mut Encoder<'_>, key: &str, value: Value<'_>) -> Result<(), Error> {
    match value.view() {
        ValueView::None => enc.encode_null(key),
        ValueView::Str(s) => enc.encode_str(key, s.as_str()),
        ValueView::Char(c) => enc.encode_str(key, c.encode_utf8(&mut [0; 4])),
        other => enc.encode(key, other),
    }
    .map_err(|err| encode_error(key, err))
}
