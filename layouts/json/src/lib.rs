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

//! Single-line JSON layout for formatting structured log records.
//!
//! [`JsonLayout`] formats each [`Record`] as a single-line JSON object containing:
//! - `timestamp`: an RFC 3339 timestamp with configurable fractional-second
//!   [`JsonLayout::precision`] and timezone offset or UTC `Z` suffix;
//! - `level`: the severity name (`TRACE`..=`FATAL4`);
//! - `module_path`: [`Record::module_path`] (omitted when unset);
//! - `file`: [`Record::file`] (omitted when unset);
//! - `line`: [`Record::line`] (omitted when unset);
//! - `column`: [`Record::column`] (omitted when unset);
//! - `message`: [`Record::payload`];
//! - `attributes`: structured [`Record::key_values`] in callsite insertion order (omitted when
//!   empty);
//! - `context`: structured [`Diagnostic`] entries (omitted when empty).
//!
//! Both `attributes` and `context` emit each key once, in order of its last entry.
//!
//! [`jiff`] is re-exported at the crate root so callers can configure [`TimeZone`] without adding a
//! separate dependency.
//!
//! # Examples
//!
//! ```
//! use logforth_core::LoggerBuilder;
//! use logforth_core::append::Testing;
//! use logforth_layout_json::JsonLayout;
//!
//! let layout = JsonLayout::new().utc();
//! let logger = LoggerBuilder::new()
//!     .dispatch(|d| d.append(Testing::new().with_layout(layout)))
//!     .build();
//!
//! logforth_core::info!(logger, ["port" = 8080], "server started");
//! ```

#![cfg_attr(docsrs, feature(doc_cfg))]
#![deny(missing_docs)]

pub extern crate jiff;

use std::borrow::Cow;

use jiff::Timestamp;
use jiff::fmt::StdFmtWrite;
use jiff::fmt::temporal::DateTimePrinter;
use jiff::tz::TimeZone;
use logforth_core::Diagnostic;
use logforth_core::Error;
use logforth_core::kv::KeyValues;
use logforth_core::kv::KeyView;
use logforth_core::kv::ValueView;
use logforth_core::layout::Layout;
use logforth_core::record::Record;
use serde::Serialize;

/// A [`Layout`] that formats log records as single-line JSON objects.
///
/// Output format:
///
/// ```json
/// {"timestamp":"2024-08-11T22:44:57.172051+08:00","level":"ERROR","module_path":"file","file":"examples/file.rs","line":51,"column":5,"message":"Hello error!"}
/// {"timestamp":"2024-08-11T22:44:57.172187+08:00","level":"WARN","module_path":"file","file":"examples/file.rs","line":52,"column":5,"message":"Hello warn!"}
/// {"timestamp":"2024-08-11T22:44:57.172246+08:00","level":"INFO","module_path":"file","file":"examples/file.rs","line":53,"column":5,"message":"Hello info!"}
/// {"timestamp":"2024-08-11T22:44:57.172300+08:00","level":"DEBUG","module_path":"file","file":"examples/file.rs","line":54,"column":5,"message":"Hello debug!"}
/// {"timestamp":"2024-08-11T22:44:57.172353+08:00","level":"TRACE","module_path":"file","file":"examples/file.rs","line":55,"column":5,"message":"Hello trace!"}
/// ```
///
/// # Structured Fields
///
/// [`Record::key_values`] are serialized under `attributes` in callsite insertion order, and
/// [`Diagnostic`] entries are serialized under `context`. Each object is omitted when empty,
/// keeping user keys separate from top-level fields. Within each object, duplicate keys resolve
/// to their last value and position.
///
/// # Timestamps
///
/// Timestamps can be configured with [`JsonLayout::precision`] (default: `6` for microseconds),
/// [`JsonLayout::timezone`] (default: [`TimeZone::system`]), and [`JsonLayout::utc`].
///
/// # Errors
///
/// [`Layout::format`] returns an [`Error`] without modifying `buf` if [`Record::time`] falls
/// outside [`Timestamp`]'s representable range, if visiting [`Record::key_values`] or
/// [`Diagnostic`] fails, or if JSON serialization fails.
///
/// # Examples
///
/// ```
/// use logforth_layout_json::JsonLayout;
///
/// let json_layout = JsonLayout::new().utc();
/// ```
#[derive(Debug, Clone)]
pub struct JsonLayout {
    precision: u8,
    timezone: Option<TimeZone>,
}

impl Default for JsonLayout {
    fn default() -> Self {
        Self::new()
    }
}

impl JsonLayout {
    /// Creates a new [`JsonLayout`] using microsecond timestamp precision and the system timezone.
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
    /// use logforth_layout_json::JsonLayout;
    ///
    /// let layout = JsonLayout::new().precision(3);
    /// ```
    pub fn precision(mut self, precision: u8) -> Self {
        self.precision = precision;
        self
    }

    /// Formats record timestamps with the numeric offset of `tz` (`+HH:MM`, or `+00:00` for
    /// [`TimeZone::UTC`]).
    ///
    /// Defaults to [`TimeZone::system`]. Overrides any prior call to [`JsonLayout::utc`].
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_layout_json::JsonLayout;
    /// use logforth_layout_json::jiff::tz::TimeZone;
    ///
    /// let layout = JsonLayout::new().timezone(TimeZone::UTC);
    /// ```
    pub fn timezone(mut self, tz: TimeZone) -> Self {
        self.timezone = Some(tz);
        self
    }

    /// Formats record timestamps in UTC with the `Z` (Zulu) suffix instead of a numeric offset.
    ///
    /// Overrides any prior call to [`JsonLayout::timezone`].
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_layout_json::JsonLayout;
    ///
    /// let layout = JsonLayout::new().utc();
    /// ```
    pub fn utc(mut self) -> Self {
        self.timezone = None;
        self
    }
}

#[derive(Clone, Copy)]
struct FormattedTimestamp<'a> {
    ts: Timestamp,
    precision: u8,
    timezone: Option<&'a TimeZone>,
}

impl std::fmt::Display for FormattedTimestamp<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let printer = DateTimePrinter::new().precision(Some(self.precision));
        match self.timezone {
            Some(tz) => {
                printer.print_timestamp_with_offset(&self.ts, tz.to_offset(self.ts), StdFmtWrite(f))
            }
            None => printer.print_timestamp(&self.ts, StdFmtWrite(f)),
        }
        .map_err(|_| std::fmt::Error)
    }
}

impl Serialize for FormattedTimestamp<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[derive(Serialize)]
struct RecordLine<'a> {
    timestamp: FormattedTimestamp<'a>,
    level: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    module_path: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    file: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    column: Option<u32>,
    message: std::fmt::Arguments<'a>,
    #[serde(skip_serializing_if = "KeyValues::is_empty")]
    attributes: KeyValues<'a>,
}

#[derive(Clone, Copy)]
struct FastSeen {
    keys: [&'static str; 8],
    len: usize,
}

impl FastSeen {
    const fn new() -> Self {
        Self {
            keys: [""; 8],
            len: 0,
        }
    }

    fn insert_unique(&mut self, key: KeyView<'_>) -> bool {
        let Some(s) = key.to_static_str() else {
            return false;
        };
        if self.len == self.keys.len() || self.keys[..self.len].contains(&s) {
            return false;
        }
        self.keys[self.len] = s;
        self.len += 1;
        true
    }
}

impl Layout for JsonLayout {
    fn format(
        &self,
        record: &Record,
        diags: &dyn Diagnostic,
        buf: &mut Vec<u8>,
    ) -> Result<(), Error> {
        let ts = Timestamp::try_from(record.time())
            .map_err(|err| Error::new("invalid record timestamp").with_source(err))?;

        let record_line = RecordLine {
            timestamp: FormattedTimestamp {
                ts,
                precision: self.precision,
                timezone: self.timezone.as_ref(),
            },
            level: record.level().name(),
            module_path: record.module_path(),
            file: record.file(),
            line: record.line(),
            column: record.column(),
            message: record.payload(),
            attributes: record.key_values(),
        };

        let start_len = buf.len();
        if let Err(err) = serde_json::to_writer(&mut *buf, &record_line) {
            buf.truncate(start_len);
            return Err(make_error(err));
        }

        let record_end = buf.len();
        let mut seen = FastSeen::new();
        let mut needs_dedup = false;
        let mut has_diag = false;
        if let Err(err) = diags.visit(&mut |key: KeyView, value: ValueView| {
            if !needs_dedup {
                if seen.insert_unique(key) {
                    write_entry(buf, &mut has_diag, key, value)?;
                } else {
                    needs_dedup = true;
                }
            }
            Ok(())
        }) {
            buf.truncate(start_len);
            return Err(err);
        }
        if needs_dedup {
            return rewrite_dedup_context(diags, start_len, record_end, buf);
        }
        if has_diag {
            buf.extend_from_slice(b"}}");
        }
        Ok(())
    }
}

fn make_error(src: impl Into<Box<dyn std::error::Error + Send + Sync + 'static>>) -> Error {
    Error::new("failed to serialize log record").with_source(src)
}

fn write_entry(
    buf: &mut Vec<u8>,
    has_diag: &mut bool,
    key: KeyView,
    value: ValueView,
) -> Result<(), Error> {
    if !*has_diag {
        *has_diag = true;
        let popped = buf.pop();
        debug_assert_eq!(popped, Some(b'}'));
        buf.extend_from_slice(b",\"context\":{");
    } else {
        buf.push(b',');
    }
    serde_json::to_writer(&mut *buf, &key).map_err(make_error)?;
    buf.push(b':');
    serde_json::to_writer(buf, &value).map_err(make_error)
}

#[cold]
fn rewrite_dedup_context(
    diags: &dyn Diagnostic,
    start_len: usize,
    record_end: usize,
    buf: &mut Vec<u8>,
) -> Result<(), Error> {
    buf.truncate(record_end - 1);
    buf.push(b'}');
    let mut has_diag = false;
    let mut last_idx: Vec<(Cow<'static, str>, usize)> = Vec::new();
    let mut idx = 0;
    diags
        .visit(&mut |key: KeyView, _: ValueView| {
            if let Some((_, last)) = last_idx.iter_mut().find(|(name, _)| name == key.as_str()) {
                *last = idx;
            } else {
                last_idx.push((key.to_cow(), idx));
            }
            idx += 1;
            Ok(())
        })
        .inspect_err(|_| buf.truncate(start_len))?;
    idx = 0;
    diags
        .visit(&mut |key: KeyView, value: ValueView| {
            let emit = last_idx
                .iter()
                .any(|(name, last)| *last == idx && name == key.as_str());
            idx += 1;
            if emit {
                write_entry(buf, &mut has_diag, key, value)?;
            }
            Ok(())
        })
        .inspect_err(|_| buf.truncate(start_len))?;
    if has_diag {
        buf.extend_from_slice(b"}}");
    }
    Ok(())
}
