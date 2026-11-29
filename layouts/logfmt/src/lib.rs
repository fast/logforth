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
//! established by [`go-logfmt/logfmt`](https://github.com/go-logfmt/logfmt).
//!
//! [`LogfmtLayout`] implements [`Layout`] by rendering each [`Record`] as space-separated
//! `key=value` pairs on a single line:
//! - `timestamp`: an RFC 3339 timestamp with configurable fractional-second
//!   [`LogfmtLayout::precision`] and timezone offset or UTC `Z` suffix;
//! - `level`: the severity name (`TRACE`..=`FATAL4`);
//! - `module`: [`Record::module_path`] (omitted when unset);
//! - `position`: `{filename}:{line}` derived from [`Record::filename`] and [`Record::line`]
//!   (omitted when [`Record::filename`] is unset);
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

use std::fmt;
use std::io::Write;

use jiff::Timestamp;
use jiff::fmt::temporal::DateTimePrinter;
use jiff::tz::TimeZone;
use logforth_core::Diagnostic;
use logforth_core::Error;
use logforth_core::kv::KeyView;
use logforth_core::kv::ValueView;
use logforth_core::layout::Layout;
use logforth_core::record::Record;

/// A [`Layout`] that formats log records as single-line [`logfmt`](https://brandur.org/logfmt)
/// `key=value` pairs.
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
/// # Encoding
///
/// Key and value encoding follows [`go-logfmt/logfmt`](https://github.com/go-logfmt/logfmt):
/// - Keys strip whitespace, `'='`, `'"'`, and control characters; keys that are empty after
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
/// [`Layout::format`] returns an [`Error`] if [`Record::time`] falls outside [`jiff::Timestamp`]'s
/// representable range, if a structured key is empty after stripping invalid characters, or if
/// visiting [`Record::key_values`] or [`Diagnostic`] returns an error.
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
}

fn is_special(c: char) -> bool {
    c.is_whitespace() || c.is_control() || matches!(c, '=' | '"')
}

fn needs_quoting(s: &str) -> bool {
    s == "null" || s.chars().any(is_special)
}

fn write_quoted_str(buf: &mut Vec<u8>, s: &str) {
    buf.push(b'"');
    let mut start = 0;
    for (i, c) in s.char_indices() {
        let escaped: &[u8] = match c {
            '"' => b"\\\"",
            '\\' => b"\\\\",
            '\n' => b"\\n",
            '\r' => b"\\r",
            '\t' => b"\\t",
            c if c.is_control() => {
                if start < i {
                    buf.extend_from_slice(&s.as_bytes()[start..i]);
                }
                write!(buf, "\\u{:04x}", c as u32).unwrap();
                start = i + c.len_utf8();
                continue;
            }
            _ => continue,
        };
        if start < i {
            buf.extend_from_slice(&s.as_bytes()[start..i]);
        }
        buf.extend_from_slice(escaped);
        start = i + c.len_utf8();
    }
    if start < s.len() {
        buf.extend_from_slice(&s.as_bytes()[start..]);
    }
    buf.push(b'"');
}

fn write_str_value(buf: &mut Vec<u8>, s: &str) {
    if needs_quoting(s) {
        write_quoted_str(buf, s);
    } else {
        buf.extend_from_slice(s.as_bytes());
    }
}

fn write_display_value(buf: &mut Vec<u8>, value: impl fmt::Display) {
    let start = buf.len();
    write!(buf, "{value}").unwrap();
    // Bytes written through `fmt::Display` are always valid UTF-8.
    let s = std::str::from_utf8(&buf[start..]).unwrap();
    if !needs_quoting(s) {
        return;
    }
    if !s.chars().any(|c| matches!(c, '"' | '\\') || c.is_control()) {
        buf.insert(start, b'"');
        buf.push(b'"');
        return;
    }
    let raw = buf.split_off(start);
    write_quoted_str(buf, std::str::from_utf8(&raw).unwrap());
}

fn write_key(buf: &mut Vec<u8>, key: &str) -> Result<(), Error> {
    if !key.is_empty() && !key.chars().any(is_special) {
        buf.push(b' ');
        buf.extend_from_slice(key.as_bytes());
        buf.push(b'=');
        return Ok(());
    }

    if !key.chars().any(|c| !is_special(c)) {
        return Err(Error::new(format!(
            "logfmt key is empty after stripping invalid chars: {key:?}"
        )));
    }

    buf.push(b' ');
    let mut start = 0;
    for (i, c) in key.char_indices() {
        if is_special(c) {
            if start < i {
                buf.extend_from_slice(&key.as_bytes()[start..i]);
            }
            start = i + c.len_utf8();
        }
    }
    if start < key.len() {
        buf.extend_from_slice(&key.as_bytes()[start..]);
    }
    buf.push(b'=');
    Ok(())
}

// Key/value encoding conventions follow logfmt (https://brandur.org/logfmt) and its Go reference
// implementation:
// - https://github.com/go-logfmt/logfmt/blob/804e98fff868b206344991c57a8182172e5ba41e/encode.go
// - https://github.com/go-logfmt/logfmt/blob/804e98fff868b206344991c57a8182172e5ba41e/jsonstring.go
fn write_kv(buf: &mut Vec<u8>, key: &str, value: ValueView) -> Result<(), Error> {
    write_key(buf, key)?;
    match value {
        ValueView::None => buf.extend_from_slice(b"null"),
        ValueView::BorrowedStr(s) | ValueView::StaticStr(s) => write_str_value(buf, s),
        ValueView::Bool(b) => buf.extend_from_slice(if b { b"true" } else { b"false" }),
        ValueView::I64(v) => write!(buf, "{v}").unwrap(),
        ValueView::U64(v) => write!(buf, "{v}").unwrap(),
        ValueView::F64(v) => write!(buf, "{v}").unwrap(),
        ValueView::I128(v) => write!(buf, "{v}").unwrap(),
        ValueView::U128(v) => write!(buf, "{v}").unwrap(),
        ValueView::Char(c) => {
            let mut utf8 = [0u8; 4];
            write_str_value(buf, c.encode_utf8(&mut utf8));
        }
        other => write_display_value(buf, other),
    }
    Ok(())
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
        let printer = DateTimePrinter::new().precision(Some(self.precision));
        match &self.timezone {
            Some(tz) => printer.print_timestamp_with_offset(&ts, tz.to_offset(ts), &mut *buf),
            None => printer.print_timestamp(&ts, &mut *buf),
        }
        .unwrap();

        buf.extend_from_slice(b" level=");
        buf.extend_from_slice(record.level().name().as_bytes());

        if let Some(module) = record.module_path() {
            buf.extend_from_slice(b" module=");
            write_str_value(buf, module);
        }

        if let Some(file) = record.filename() {
            let line = record.line().unwrap_or_default();
            buf.extend_from_slice(b" position=");
            write_display_value(buf, format_args!("{file}:{line}"));
        }

        buf.extend_from_slice(b" message=");
        match record.payload_static() {
            Some(msg) => write_str_value(buf, msg),
            None => write_display_value(buf, record.payload()),
        }

        let mut visit = |key: KeyView, value: ValueView| write_kv(buf, key.as_str(), value);
        record.key_values().visit(&mut visit)?;
        diags.visit(&mut visit)
    }
}
