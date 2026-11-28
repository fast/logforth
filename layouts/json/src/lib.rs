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

//! A JSON layout for formatting log records.

#![cfg_attr(docsrs, feature(doc_cfg))]
#![deny(missing_docs)]

pub extern crate jiff;

use jiff::Timestamp;
use jiff::fmt::StdFmtWrite;
use jiff::fmt::temporal::DateTimePrinter;
use jiff::tz::TimeZone;
use logforth_core::Diagnostic;
use logforth_core::Error;
use logforth_core::kv::KeyView;
use logforth_core::kv::ValueView;
use logforth_core::layout::Layout;
use logforth_core::record::Record;
use serde::Serialize;
use serde_json::Map;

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

/// A JSON layout for formatting log records.
///
/// Output format:
///
/// ```json
/// {"timestamp":"2024-08-11T22:44:57.172051+08:00","level":"ERROR","module_path":"file","file":"examples/file.rs","line":51,"message":"Hello error!"}
/// {"timestamp":"2024-08-11T22:44:57.172187+08:00","level":"WARN","module_path":"file","file":"examples/file.rs","line":52,"message":"Hello warn!"}
/// {"timestamp":"2024-08-11T22:44:57.172246+08:00","level":"INFO","module_path":"file","file":"examples/file.rs","line":53,"message":"Hello info!"}
/// {"timestamp":"2024-08-11T22:44:57.172300+08:00","level":"DEBUG","module_path":"file","file":"examples/file.rs","line":54,"message":"Hello debug!"}
/// {"timestamp":"2024-08-11T22:44:57.172353+08:00","level":"TRACE","module_path":"file","file":"examples/file.rs","line":55,"message":"Hello trace!"}
/// ```
///
/// # Examples
///
/// ```
/// use logforth_layout_json::JsonLayout;
///
/// let json_layout = JsonLayout::new();
/// ```
#[derive(Debug, Clone)]
pub struct JsonLayout {
    zone: TimestampZone,
    precision: TimestampPrecision,
}

impl Default for JsonLayout {
    fn default() -> Self {
        Self::new()
    }
}

impl JsonLayout {
    /// Creates a new [`JsonLayout`] using the system timezone and microsecond timestamp precision.
    pub fn new() -> Self {
        Self {
            zone: TimestampZone::Offset(TimeZone::system()),
            precision: TimestampPrecision::default(),
        }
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
        self.zone = TimestampZone::Offset(tz);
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
    /// use logforth_layout_json::JsonLayout;
    /// use logforth_layout_json::TimestampPrecision;
    ///
    /// let layout = JsonLayout::new().timestamp_precision(TimestampPrecision::Millis);
    /// ```
    pub fn timestamp_precision(mut self, precision: TimestampPrecision) -> Self {
        self.precision = precision;
        self
    }
}

fn collect_kv(
    kvs: &mut Map<String, serde_json::Value>,
    key: KeyView,
    value: ValueView,
) -> Result<(), Error> {
    let key = key.to_string();
    let value = serde_json::to_value(value).unwrap_or_else(|_| value.to_string().into());
    kvs.insert(key, value);
    Ok(())
}

#[derive(Debug, Clone, Copy)]
struct FormattedTimestamp<'a> {
    ts: Timestamp,
    zone: &'a TimestampZone,
    precision: TimestampPrecision,
}

impl std::fmt::Display for FormattedTimestamp<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let printer = DateTimePrinter::new().precision(Some(self.precision.digits()));
        match self.zone {
            TimestampZone::Offset(tz) => {
                printer.print_timestamp_with_offset(&self.ts, tz.to_offset(self.ts), StdFmtWrite(f))
            }
            TimestampZone::Utc => printer.print_timestamp(&self.ts, StdFmtWrite(f)),
        }
        .map_err(|_| std::fmt::Error)
    }
}

impl Serialize for FormattedTimestamp<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[derive(Debug, Clone, Serialize)]
struct RecordLine<'a> {
    timestamp: FormattedTimestamp<'a>,
    level: &'a str,
    module_path: &'a str,
    file: &'a str,
    line: u32,
    message: std::fmt::Arguments<'a>,
    #[serde(skip_serializing_if = "Map::is_empty")]
    kvs: Map<String, serde_json::Value>,
    #[serde(skip_serializing_if = "Map::is_empty")]
    diags: Map<String, serde_json::Value>,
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

        let mut record_line = RecordLine {
            timestamp: FormattedTimestamp {
                ts,
                zone: &self.zone,
                precision: self.precision,
            },
            level: record.level().name(),
            module_path: record.module_path().unwrap_or_default(),
            file: record.file().unwrap_or_default(),
            line: record.line().unwrap_or_default(),
            message: record.payload(),
            kvs: Map::new(),
            diags: Map::new(),
        };

        let kvs = record.key_values();
        kvs.visit(&mut |key: KeyView, value: ValueView| {
            collect_kv(&mut record_line.kvs, key, value)
        })?;
        diags.visit(&mut |key: KeyView, value: ValueView| {
            collect_kv(&mut record_line.diags, key, value)
        })?;

        serde_json::to_writer(&mut *buf, &record_line)
            .map_err(|err| Error::new("failed to serialize log record").with_source(err))
    }
}
