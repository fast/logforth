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

//! Single-line JSON layout for [Google Cloud Structured Logging].
//!
//! [`GoogleCloudLoggingLayout`] implements [`Layout`] by serializing each [`Record`] and its
//! [`Context`] as a single-line JSON object whose top-level keys match Google Cloud
//! Logging's special payload fields:
//! - `severity`: [`Record::level`] maps to one of eight Google Cloud `LogSeverity` values: `DEBUG`,
//!   `INFO`, `NOTICE`, `WARNING`, `ERROR`, `CRITICAL`, `ALERT`, or `EMERGENCY`;
//! - `timestamp`: UTC RFC 3339 timestamp derived from [`Record::time`];
//! - `message`: [`Record::message`], when present;
//! - `logging.googleapis.com/labels`: indexed string labels selected via
//!   [`GoogleCloudLoggingLayout::label_keys`] (omitted when empty);
//! - `logging.googleapis.com/trace`, `logging.googleapis.com/spanId`, and
//!   `logging.googleapis.com/trace_sampled`: Cloud Trace correlation fields extracted from
//!   [`Context`] when [`GoogleCloudLoggingLayout::trace_project_id`] is configured;
//! - `logging.googleapis.com/sourceLocation`: `file`, `line`, and `function`
//!   ([`Record::module_path`]), omitted when all three are unset;
//! - remaining [`Context`] entries and [`Record::attributes`] flattened at the top level.
//!
//! Each JSON object has unique keys. At the top level, metadata emitted by the layout takes
//! precedence over record attributes, which in turn take precedence over context entries.
//!
//! [Google Cloud Structured Logging]: https://cloud.google.com/logging/docs/structured-logging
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
//! use logforth_layout_google_cloud_logging::GoogleCloudLoggingLayout;
//!
//! let layout = GoogleCloudLoggingLayout::new()
//!     .trace_project_id("my-gcp-project")
//!     .label_keys(["env"]);
//! let logger = LoggerBuilder::new()
//!     .append(Testing::new().layout(layout))
//!     .build();
//!
//! let attrs = [
//!     (Key::new("env"), Value::static_str("prod")),
//!     (Key::new("port"), Value::u64(8080)),
//! ];
//! let record = RecordBuilder::now()
//!     .level(Level::Info)
//!     .attributes(&attrs)
//!     .message(Message::new("server started"))
//!     .build();
//! logger.log(&record);
//! ```

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::collections::HashSet;

use logforth_core::context::Context;
use logforth_core::error::Error;
use logforth_core::kv::Fields;
use logforth_core::kv::Key;
use logforth_core::kv::KeyOwned;
use logforth_core::kv::Value;
use logforth_core::kv::ValueOwned;
use logforth_core::kv::ValueView;
use logforth_core::layout::Layout;
use logforth_core::record::Level;
use logforth_core::record::Message;
use logforth_core::record::Record;
use serde::Serialize;

// Keep synchronized with "Appendix: Key-Value Naming Conventions" in DESIGN.md.
const KEY_TRACE_ID: &str = "trace_id";
const KEY_SPAN_ID: &str = "span_id";
const KEY_TRACE_FLAGS: &str = "trace_flags";

/// A [`Layout`] that formats log records for [Google Cloud Structured Logging].
///
/// Output format:
///
/// ```json
/// {"severity":"INFO","timestamp":"2025-04-02T10:34:33.225602Z","message":"Hello label value!","logging.googleapis.com/labels":{"label1":"this is a label value"},"logging.googleapis.com/trace":"projects/project-id/traces/612b91406b684ece2c4137ce0f3fd668","logging.googleapis.com/sourceLocation":{"file":"examples/google_cloud_logging.rs","line":64,"function":"main"}}
/// ```
///
/// # Severity Mapping
///
/// [`Level`] variants (`1..=24`) map to Google Cloud `LogSeverity` strings as follows:
/// - [`Level::Trace`]..=[`Level::Debug4`] -> `"DEBUG"`
/// - [`Level::Info`], [`Level::Info2`] -> `"INFO"`
/// - [`Level::Info3`], [`Level::Info4`] -> `"NOTICE"`
/// - [`Level::Warn`]..=[`Level::Warn4`] -> `"WARNING"`
/// - [`Level::Error`]..=[`Level::Error4`] -> `"ERROR"`
/// - [`Level::Fatal`], [`Level::Fatal2`] -> `"CRITICAL"`
/// - [`Level::Fatal3`] -> `"ALERT"`
/// - [`Level::Fatal4`] -> `"EMERGENCY"`
///
/// # Trace Correlation and Labels
///
/// With [`GoogleCloudLoggingLayout::trace_project_id`], a [`Context`] `trace_id` becomes
/// `logging.googleapis.com/trace` in the form `projects/<project_id>/traces/<trace_id>`.
/// The optional `span_id` becomes `logging.googleapis.com/spanId`. Bit 0 of the optional
/// two-digit hexadecimal `trace_flags` string becomes `logging.googleapis.com/trace_sampled`.
/// Trace and span IDs must be non-zero ASCII hex strings of 32 and 16 digits, respectively.
///
/// [`GoogleCloudLoggingLayout::label_keys`] writes selected fields as strings under
/// `logging.googleapis.com/labels`. Other fields appear at the top level.
///
/// # Field Precedence
///
/// Payload fields and labels each use the last value per key, with [`Record::attributes`] taking
/// precedence over [`Context`]. Both groups are sorted by key. Metadata emitted by the layout
/// overrides matching top-level fields. For example, a supplied `logging.googleapis.com/trace`
/// passes through unless the layout generates a trace for this record.
///
/// Each nested object keeps the last occurrence of each key in its original position. This
/// also applies to objects in arrays. Array elements keep their order and multiplicity.
///
/// # Errors
///
/// [`Layout::format`] returns an [`Error`] if [`Record::time`] falls outside `jiff::Timestamp`'s
/// representable range, if visiting [`Context`] fails, or if JSON serialization fails.
///
/// [Google Cloud Structured Logging]: https://cloud.google.com/logging/docs/structured-logging
///
/// # Examples
///
/// ```
/// use logforth_layout_google_cloud_logging::GoogleCloudLoggingLayout;
///
/// let layout = GoogleCloudLoggingLayout::new();
/// ```
#[derive(Debug, Clone)]
pub struct GoogleCloudLoggingLayout {
    trace_project_id: Option<String>,
    label_keys: BTreeSet<String>,
}

impl Default for GoogleCloudLoggingLayout {
    fn default() -> Self {
        Self::new()
    }
}

impl GoogleCloudLoggingLayout {
    /// Creates a new [`GoogleCloudLoggingLayout`] with no trace project ID or label keys.
    pub const fn new() -> Self {
        Self {
            trace_project_id: None,
            label_keys: BTreeSet::new(),
        }
    }

    /// Sets the Google Cloud project ID used to correlate logs with Cloud Trace.
    ///
    /// Extracts `trace_id`, optional `span_id`, and optional two-digit hexadecimal `trace_flags`
    /// from [`Context`]. Bit 0 of `trace_flags` is emitted as
    /// `logging.googleapis.com/trace_sampled`.
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_layout_google_cloud_logging::GoogleCloudLoggingLayout;
    ///
    /// let layout = GoogleCloudLoggingLayout::new().trace_project_id("project-id");
    /// ```
    pub fn trace_project_id(mut self, project_id: impl Into<String>) -> Self {
        self.trace_project_id = Some(project_id.into());
        self
    }

    /// Extends the set of structured keys routed to `logging.googleapis.com/labels`.
    ///
    /// Matching keys are emitted under `logging.googleapis.com/labels` instead of the flattened
    /// payload. Because Cloud Logging labels are indexed `string -> string` pairs, non-string
    /// values are formatted into JSON strings via [`Display`][std::fmt::Display].
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_layout_google_cloud_logging::GoogleCloudLoggingLayout;
    ///
    /// let layout = GoogleCloudLoggingLayout::new().label_keys(["label1", "label2"]);
    /// ```
    pub fn label_keys(mut self, label_keys: impl IntoIterator<Item = impl Into<String>>) -> Self {
        let label_keys = label_keys.into_iter().map(Into::into);
        self.label_keys.extend(label_keys);
        self
    }
}

// Aligns OpenTelemetry SeverityNumber 1..=24 (`Level`) with Google Cloud `LogSeverity`:
// https://github.com/GoogleCloudPlatform/opentelemetry-operations-go/blob/0a988c5b/exporter/collector/logs.go#L78-L106
const fn level_to_gcp_severity(level: Level) -> &'static str {
    match level {
        Level::Trace
        | Level::Trace2
        | Level::Trace3
        | Level::Trace4
        | Level::Debug
        | Level::Debug2
        | Level::Debug3
        | Level::Debug4 => "DEBUG",
        Level::Info | Level::Info2 => "INFO",
        Level::Info3 | Level::Info4 => "NOTICE",
        Level::Warn | Level::Warn2 | Level::Warn3 | Level::Warn4 => "WARNING",
        Level::Error | Level::Error2 | Level::Error3 | Level::Error4 => "ERROR",
        Level::Fatal | Level::Fatal2 => "CRITICAL",
        Level::Fatal3 => "ALERT",
        Level::Fatal4 => "EMERGENCY",
    }
}

fn value_to_cow_str(value: Value<'_>) -> Cow<'static, str> {
    match value.view() {
        ValueView::Str(s) => s.to_cow(),
        other => Cow::Owned(other.to_string()),
    }
}

enum PayloadValue<'a> {
    Attribute(Value<'a>),
    Context(ValueOwned),
}

impl Serialize for PayloadValue<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let value = match self {
            Self::Context(value) => return value.serialize(serializer),
            Self::Attribute(value) => value,
        };
        match value.view() {
            ValueView::List(list) => serializer.collect_seq(list.iter().map(Self::Attribute)),
            ValueView::Map(fields) => serializer.collect_map(
                unique_fields(fields).map(|(key, value)| (key, Self::Attribute(value))),
            ),
            other => other.serialize(serializer),
        }
    }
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

// Small objects can look ahead without allocating. For larger objects, a reverse
// pass finds the shadowed positions without evaluating their values.
fn unique_fields<'a>(fields: Fields<'a>) -> impl Iterator<Item = (Key<'a>, Value<'a>)> {
    let mut entries = fields.iter().enumerate();
    let mut shadowed = (fields.len() > 16).then(|| {
        let mut seen = HashSet::with_capacity(fields.len());
        let mut indices = Vec::new();
        for (i, (key, _)) in entries.clone().rev() {
            if !seen.insert(key.as_str()) {
                indices.push(i);
            }
        }
        indices.into_iter().rev().peekable()
    });

    std::iter::from_fn(move || {
        while let Some((i, (key, value))) = entries.next() {
            let skip = match &mut shadowed {
                Some(indices) => indices.next_if_eq(&i).is_some(),
                None => entries.clone().any(|(_, (other, _))| other == key),
            };
            if !skip {
                return Some((key, value));
            }
        }
        None
    })
}

fn valid_id(value: Value<'_>, digits: usize) -> Option<&str> {
    value.to_str().filter(|s| {
        s.len() == digits
            && s.bytes().all(|b| b.is_ascii_hexdigit())
            && s.bytes().any(|b| b != b'0')
    })
}

fn copy_id<const N: usize>(value: Value<'_>) -> Option<[u8; N]> {
    valid_id(value, N)?.as_bytes().try_into().ok()
}

fn parse_trace_sampled(value: Value<'_>) -> Option<bool> {
    let s = value.to_str()?;
    if s.len() != 2 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let flags = u8::from_str_radix(s, 16).ok()?;
    Some((flags & 0x01) != 0)
}

#[derive(Serialize)]
struct SourceLocation<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    file: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    function: Option<&'a str>,
}

fn serialize_sorted_fields<S: serde::Serializer, K: Eq + Serialize, V: Serialize>(
    fields: &[(K, V)],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_map(
        fields
            .chunk_by(|a, b| a.0 == b.0)
            .filter_map(|group| group.last())
            .map(|(key, value)| (key, value)),
    )
}

#[derive(Serialize)]
struct RecordLine<'a> {
    #[serde(flatten, serialize_with = "serialize_sorted_fields")]
    extra_fields: Vec<(Cow<'a, str>, PayloadValue<'a>)>,
    severity: &'a str,
    timestamp: jiff::Timestamp,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<Message<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[serde(rename = "logging.googleapis.com/labels")]
    #[serde(serialize_with = "serialize_sorted_fields")]
    labels: Vec<(KeyOwned, Cow<'static, str>)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "logging.googleapis.com/trace")]
    trace: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "logging.googleapis.com/spanId")]
    span_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "logging.googleapis.com/trace_sampled")]
    trace_sampled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "logging.googleapis.com/sourceLocation")]
    source_location: Option<SourceLocation<'a>>,
}

impl Layout for GoogleCloudLoggingLayout {
    fn format(&self, record: &Record, ctx: &dyn Context, buf: &mut Vec<u8>) -> Result<(), Error> {
        let timestamp = jiff::Timestamp::try_from(record.time())
            .map_err(|err| Error::new("invalid record timestamp").with_source(err))?;

        let mut ctx_trace = None;
        let mut ctx_span = None;
        let mut trace = None;
        let mut span_id = None;
        let mut trace_sampled = None;
        if let Some(project_id) = &self.trace_project_id {
            ctx.visit(&mut |key: Key, value: Value| {
                match key.as_str() {
                    KEY_TRACE_ID => ctx_trace = copy_id::<32>(value),
                    KEY_SPAN_ID => ctx_span = copy_id::<16>(value),
                    KEY_TRACE_FLAGS => trace_sampled = parse_trace_sampled(value),
                    _ => {}
                }
                Ok(())
            })?;

            if let Some(id) = ctx_trace {
                let id = std::str::from_utf8(&id).expect("validated hex trace ID");
                trace = Some(format!("projects/{project_id}/traces/{id}"));
                span_id = ctx_span
                    .as_ref()
                    .map(|span| std::str::from_utf8(span).expect("validated hex span ID"));
            } else {
                trace_sampled = None;
            }
        }

        let source_location = match (record.file(), record.line(), record.module_path()) {
            (None, None, None) => None,
            (file, line, function) => Some(SourceLocation {
                file,
                line,
                function,
            }),
        };

        let mut labels = Vec::new();
        let mut payload_fields = Vec::new();
        let mut route_to_payload = |key: Key, value: Value| {
            if self.label_keys.contains(key.as_str()) {
                labels.push((key.to_owned(), value_to_cow_str(value)));
                return false;
            }
            match key.as_str() {
                "severity" | "timestamp" => false,
                "message" => record.message().is_none(),
                "logging.googleapis.com/trace" => trace.is_none(),
                "logging.googleapis.com/spanId" => span_id.is_none(),
                "logging.googleapis.com/trace_sampled" => trace_sampled.is_none(),
                "logging.googleapis.com/sourceLocation" => source_location.is_none(),
                _ => true,
            }
        };

        ctx.visit(&mut |key: Key, value: Value| {
            let consumed = trace.is_some()
                && match key.as_str() {
                    KEY_TRACE_ID => true,
                    KEY_SPAN_ID => span_id.is_some(),
                    KEY_TRACE_FLAGS => trace_sampled.is_some(),
                    _ => false,
                };
            if !consumed && route_to_payload(key, value) {
                // Context borrows end when the visitor returns.
                payload_fields.push((key.to_cow(), PayloadValue::Context(snapshot_value(value))));
            }
            Ok(())
        })?;

        let attributes = record.attributes();
        payload_fields.reserve_exact(attributes.len());
        for (key, value) in attributes {
            if route_to_payload(key, value) {
                payload_fields.push((Cow::Borrowed(key.as_str()), PayloadValue::Attribute(value)));
            }
        }

        // Only after routing do we know whether the layout will emit a labels object.
        if !labels.is_empty() {
            payload_fields.retain(|(key, _)| key != "logging.googleapis.com/labels");
        }

        // Stable sorting preserves precedence within each key so the last entry wins.
        payload_fields.sort_by(|a, b| a.0.cmp(&b.0));
        labels.sort_by(|a, b| a.0.cmp(&b.0));

        let record_line = RecordLine {
            extra_fields: payload_fields,
            timestamp,
            severity: level_to_gcp_severity(record.level()),
            message: record.message(),
            labels,
            trace,
            span_id,
            trace_sampled,
            source_location,
        };

        serde_json::to_writer(&mut *buf, &record_line)
            .map_err(|err| Error::new("failed to serialize log record").with_source(err))
    }
}
