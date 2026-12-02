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

//! Single-line [`logfmt`](https://brandur.org/logfmt) (`key=value`) layout for formatting log
//! records.
//!
//! `logfmt` originated in Heroku's router and operational log conventions (documented and named by
//! Brandur Leach in [*logfmt*](https://brandur.org/logfmt) and early Go tooling in
//! [`kr/logfmt`](https://github.com/kr/logfmt)), with symmetric encoding and decoding conventions
//! established by [`go-logfmt/logfmt`](https://github.com/go-logfmt/logfmt). Field encoding is
//! backed by [`logforth_logfmt`].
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
//! - `message`: [`Record::payload`], followed by [`Record::key_values`] and [`Diagnostic`] entries.
//!
//! [`jiff`] is re-exported at the crate root so callers can configure [`TimeZone`] without adding a
//! separate dependency.
//!
//! # Examples
//!
//! ```
//! use logforth_core::LoggerBuilder;
//! use logforth_core::append::Testing;
//! use logforth_layout_logfmt::LogfmtLayout;
//!
//! let layout = LogfmtLayout::new().utc();
//! let logger = LoggerBuilder::new()
//!     .dispatch(|d| d.append(Testing::new().with_layout(layout)))
//!     .build();
//!
//! logforth_core::info!(logger, ["port" = 8080], "server started");
//! ```

#![cfg_attr(docsrs, feature(doc_cfg))]
#![deny(missing_docs)]

pub extern crate jiff;

use jiff::Timestamp;
use jiff::fmt::temporal::DateTimePrinter;
use jiff::tz::TimeZone;
use logforth_core::Diagnostic;
use logforth_core::Error;
use logforth_core::kv::KeyView;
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
/// Key and value encoding delegates to [`logforth_logfmt::Encoder`], following
/// [`go-logfmt/logfmt`](https://github.com/go-logfmt/logfmt) conventions:
/// - Keys strip whitespace, `'='`, `'"'`, and control characters. Keys that are empty after
///   stripping return an [`Error`].
/// - [`ValueView::None`] renders as `null`, while the literal string `"null"` is quoted as
///   `"null"`.
/// - Formatted values containing whitespace, `'='`, `'"'`, or control characters are enclosed in
///   double quotes with `\"`, `\\`, `\n`, `\r`, `\t`, and `\u00XX` escapes; other values are
///   emitted unquoted.
/// - `module` and `position` are omitted automatically when unset on [`Record`].
///
/// # Timestamps
///
/// Timestamps can be configured with [`LogfmtLayout::precision`] (default: `6` for microseconds),
/// [`LogfmtLayout::timezone`] (default: [`TimeZone::system`]), and [`LogfmtLayout::utc`].
///
/// # Errors
///
/// [`Layout::format`] returns an [`Error`] without modifying `buf` if [`Record::time`] falls
/// outside [`jiff::Timestamp`]'s representable range, if a structured key is empty after stripping
/// invalid characters, if a structured value's formatting implementation fails, or if visiting
/// [`Record::key_values`] or [`Diagnostic`] returns an error.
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
    /// Defaults to `6` (microseconds). `0` omits the fractional component (`3` for milliseconds,
    /// `9` for nanoseconds); values greater than `9` are clamped to `9`.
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

    fn do_format(
        &self,
        record: &Record,
        diags: &dyn Diagnostic,
        buf: &mut Vec<u8>,
    ) -> Result<(), Error> {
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

        match record.payload_static() {
            Some(msg) => enc
                .encode_str("message", msg)
                .map_err(|err| encode_error("message", err))?,
            None => enc
                .encode("message", record.payload())
                .map_err(|err| Error::new("failed to format record payload").with_source(err))?,
        }

        let mut visit = |key: KeyView, value: ValueView| encode_kv(&mut enc, key.as_str(), value);
        record.key_values().visit(&mut visit)?;
        diags.visit(&mut visit)
    }
}

fn encode_error(key: &str, err: EncodeError) -> Error {
    match err.kind() {
        EncodeErrorKind::InvalidKey => {
            Error::new(format!("invalid logfmt key {key:?}")).with_source(err)
        }
        _ => Error::new("failed to format logfmt value").with_source(err),
    }
}

fn encode_kv(enc: &mut Encoder<'_>, key: &str, value: ValueView<'_>) -> Result<(), Error> {
    match value {
        ValueView::Serde(v) => return encode_kv(enc, key, v.to_owned().view()),
        ValueView::None => enc.encode_null(key),
        ValueView::BorrowedStr(s) | ValueView::StaticStr(s) => enc.encode_str(key, s),
        ValueView::Char(c) => enc.encode_str(key, c.encode_utf8(&mut [0; 4])),
        _ => enc.encode(key, value),
    }
    .map_err(|err| encode_error(key, err))
}

impl Layout for LogfmtLayout {
    fn format(
        &self,
        record: &Record,
        diags: &dyn Diagnostic,
        buf: &mut Vec<u8>,
    ) -> Result<(), Error> {
        let start = buf.len();
        if let Err(err) = self.do_format(record, diags, buf) {
            buf.truncate(start);
            return Err(err);
        }
        Ok(())
    }
}
