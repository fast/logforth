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
//! - `message`: [`Record::message`], omitted when `None`;
//! - `attributes`: structured [`Record::attributes`] (omitted when empty);
//! - `context`: structured [`Context`] entries (omitted when empty).
//!
//! By default each object keeps the last occurrence of each key. Use
//! [`JsonLayout::allow_duplicate_keys`] to emit every occurrence. Custom layouts can use
//! [`JsonValue`] to apply the default rule to individual values.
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
//!     .append(Testing::new().layout(layout))
//!     .build();
//!
//! logforth_core::info!(logger, ["port" = 8080], "server started");
//! ```

pub extern crate jiff;

use std::collections::HashSet;
use std::ops::Range;

use jiff::Timestamp;
use jiff::fmt::StdFmtWrite;
use jiff::fmt::temporal::DateTimePrinter;
use jiff::tz::TimeZone;
use logforth_core::context::Context;
use logforth_core::error::Error;
use logforth_core::kv::Fields;
use logforth_core::kv::Key;
use logforth_core::kv::Value;
use logforth_core::kv::ValueOwned;
use logforth_core::kv::ValueView;
use logforth_core::layout::Layout;
use logforth_core::record::Message;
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
/// [`Record::attributes`] are serialized under `attributes`, and [`Context`] entries are
/// serialized under `context`. Each object is omitted when empty, keeping user keys
/// separate from top-level fields.
///
/// Each object keeps the last occurrence of each key at its original position. For example,
/// `x=1, y=2, x=3` produces `{"y":2,"x":3}`. This applies independently to `attributes`,
/// `context`, and nested objects, including those in arrays. Keys are case-sensitive.
/// [`JsonLayout::allow_duplicate_keys`] preserves all occurrences.
///
/// # Timestamps
///
/// [`JsonLayout::precision`] defaults to `6` for microseconds, and [`JsonLayout::timezone`]
/// defaults to [`TimeZone::system`]. Use [`JsonLayout::utc`] for UTC timestamps.
///
/// # Errors
///
/// [`Layout::format`] returns an [`Error`] if [`Record::time`] falls outside [`Timestamp`]'s
/// representable range, if visiting [`Context`] fails, or if JSON serialization fails.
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
    allow_duplicate_keys: bool,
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
            allow_duplicate_keys: false,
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

    /// Emits every occurrence of a key in input order, including in nested objects.
    ///
    /// By default each object retains only the last occurrence of each key. Enable this
    /// option only if the reader supports duplicate keys. Readers may select different
    /// values or reject the object.
    pub fn allow_duplicate_keys(mut self) -> Self {
        self.allow_duplicate_keys = true;
        self
    }

    fn value<'a>(&self, value: Value<'a>) -> JsonValue<'a> {
        if self.allow_duplicate_keys {
            JsonValue(JsonValueState::PreserveDuplicates(value))
        } else {
            JsonValue::new(value)
        }
    }
}

/// A Serde adapter that applies [`JsonLayout`]'s default key handling to a [`Value`].
///
/// Each object keeps the last occurrence of each key in its original position, including
/// objects in arrays. Array elements keep their order and multiplicity.
///
/// # Examples
///
/// ```
/// use logforth_core::kv::Key;
/// use logforth_core::kv::Value;
/// use logforth_layout_json::JsonValue;
///
/// let fields = [
///     (Key::new("x"), Value::u64(1)),
///     (Key::new("y"), Value::u64(2)),
///     (Key::new("x"), Value::u64(3)),
/// ];
/// let value = JsonValue::new(Value::map(&fields));
/// assert_eq!(serde_json::to_string(&value)?, r#"{"y":2,"x":3}"#);
/// # Ok::<(), serde_json::Error>(())
/// ```
#[derive(Debug)]
pub struct JsonValue<'a>(JsonValueState<'a>);

#[derive(Debug)]
enum JsonValueState<'a> {
    Borrowed(Value<'a>),
    Owned(ValueOwned),
    PreserveDuplicates(Value<'a>),
}

impl<'a> JsonValue<'a> {
    /// Borrows a value for serialization, leaving lazy fields unevaluated until needed.
    pub const fn new(value: Value<'a>) -> Self {
        Self(JsonValueState::Borrowed(value))
    }
}

impl JsonValue<'static> {
    /// Captures a value inside a [`Context`] visitor or another short-lived borrow.
    /// Shadowed fields are skipped without evaluating their values.
    pub fn snapshot(value: Value<'_>) -> Self {
        Self(JsonValueState::Owned(snapshot_value(value)))
    }
}

impl Serialize for JsonValue<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let value = match &self.0 {
            JsonValueState::Borrowed(value) => value,
            JsonValueState::Owned(value) => return value.serialize(serializer),
            JsonValueState::PreserveDuplicates(value) => return value.serialize(serializer),
        };
        match value.view() {
            ValueView::List(list) => serializer.collect_seq(list.iter().map(JsonValue::new)),
            ValueView::Map(fields) => serializer.collect_map(
                unique_fields(fields).map(|(key, value)| (key, JsonValue::new(value))),
            ),
            other => other.serialize(serializer),
        }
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
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<Message<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    attributes: Option<JsonValue<'a>>,
}

// Return the positions to skip in input order. Small objects need no hash table.
fn shadowed_indices<'a>(
    keys: impl ExactSizeIterator<Item = &'a [u8]> + DoubleEndedIterator + Clone,
) -> Vec<usize> {
    let mut indices = Vec::new();
    if keys.len() <= 16 {
        let mut entries = keys.enumerate();
        while let Some((i, key)) = entries.next() {
            if entries.clone().any(|(_, other)| other == key) {
                indices.push(i);
            }
        }
    } else {
        let mut seen = HashSet::with_capacity(keys.len());
        for (i, key) in keys.enumerate().rev() {
            if !seen.insert(key) {
                indices.push(i);
            }
        }
        indices.reverse();
    }
    indices
}

fn unique_fields<'a>(fields: Fields<'a>) -> impl Iterator<Item = (Key<'a>, Value<'a>)> {
    let skip = shadowed_indices(fields.iter().map(|(key, _)| key.as_str().as_bytes()));
    let mut skip = skip.into_iter().peekable();
    fields
        .iter()
        .enumerate()
        .filter_map(move |(i, entry)| skip.next_if_eq(&i).is_none().then_some(entry))
}

fn snapshot_value(value: Value<'_>) -> ValueOwned {
    match value.view() {
        ValueView::List(list) => ValueOwned::list(list.iter().map(snapshot_value)),
        ValueView::Map(fields) => {
            let mut entries = Vec::with_capacity(fields.len());
            for (key, value) in unique_fields(fields) {
                entries.push((key.to_owned(), snapshot_value(value)));
            }
            ValueOwned::map(entries)
        }
        _ => value.to_owned(),
    }
}

// A context can lend values for just one visitor call. Compare the encoded keys in the
// output buffer so we can visit once without cloning the values.
fn deduplicate_context(buf: &mut Vec<u8>, keys: &[Range<usize>]) {
    let skip = shadowed_indices(keys.iter().map(|key| &buf[key.clone()]));
    let mut removed = 0;
    for (n, &i) in skip.iter().enumerate() {
        // The last entry always survives. Move the run up to the next skipped key.
        let start = keys[i + 1].start;
        let end = skip.get(n + 1).map_or(buf.len(), |&j| keys[j].start);
        removed += start - keys[i].start;
        buf.copy_within(start..end, start - removed);
    }
    buf.truncate(buf.len() - removed);
}

impl Layout for JsonLayout {
    fn format(&self, record: &Record, ctx: &dyn Context, buf: &mut Vec<u8>) -> Result<(), Error> {
        let ts = Timestamp::try_from(record.time())
            .map_err(|err| Error::new("invalid record timestamp").with_source(err))?;

        let fields = record.attributes();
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
            message: record.message(),
            attributes: (!fields.is_empty()).then(|| self.value(fields.into())),
        };

        let make_error = |err| Error::new("failed to serialize log record").with_source(err);
        serde_json::to_writer(&mut *buf, &record_line).map_err(make_error)?;

        let mut has_ctx = false;
        let mut keys = Vec::new();
        ctx.visit(&mut |key: Key, value: Value| {
            if !has_ctx {
                has_ctx = true;
                let popped = buf.pop();
                debug_assert_eq!(popped, Some(b'}'));
                buf.extend_from_slice(b",\"context\":{");
            } else {
                buf.push(b',');
            }
            let start = buf.len();
            serde_json::to_writer(&mut *buf, &key).map_err(make_error)?;
            if !self.allow_duplicate_keys {
                keys.push(start..buf.len());
            }
            buf.push(b':');
            serde_json::to_writer(&mut *buf, &self.value(value)).map_err(make_error)?;
            Ok(())
        })?;
        if has_ctx {
            if keys.len() > 1 {
                deduplicate_context(buf, &keys);
            }
            buf.extend_from_slice(b"}}");
        }
        Ok(())
    }
}
