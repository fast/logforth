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
//! - `message`: [`Record::message`], omitted when `None`;
//! - `logging.googleapis.com/labels`: indexed string labels selected via
//!   [`GoogleCloudLoggingLayout::label_keys`] (omitted when empty);
//! - `logging.googleapis.com/trace`, `logging.googleapis.com/spanId`, and
//!   `logging.googleapis.com/trace_sampled`: Cloud Trace correlation fields extracted from
//!   [`Context`] when [`GoogleCloudLoggingLayout::trace_project_id`] is configured;
//! - `logging.googleapis.com/sourceLocation`: `file`, `line`, and `function`
//!   ([`Record::module_path`]), omitted when all three are unset;
//! - all remaining structured entries from [`Context`] and [`Record::key_values`] flattened at the
//!   top level (ingested by Cloud Logging under `jsonPayload`), with [`Record::key_values`] taking
//!   precedence over colliding [`Context`] keys.
//!
//! [Google Cloud Structured Logging]: https://cloud.google.com/logging/docs/structured-logging
//!
//! # Examples
//!
//! ```
//! use logforth_core::LoggerBuilder;
//! use logforth_core::append::Testing;
//! use logforth_layout_google_cloud_logging::GoogleCloudLoggingLayout;
//!
//! let layout = GoogleCloudLoggingLayout::new()
//!     .trace_project_id("my-gcp-project")
//!     .label_keys(["env"]);
//! let logger = LoggerBuilder::new()
//!     .append(Testing::new().layout(layout))
//!     .build();
//!
//! logforth_core::info!(logger, ["env" = "prod", "port" = 8080], "server started");
//! ```

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::collections::BTreeSet;

use logforth_core::context::Context;
use logforth_core::error::Error;
use logforth_core::kv::KeyView;
use logforth_core::kv::ValueOwned;
use logforth_core::kv::ValueView;
use logforth_core::layout::Layout;
use logforth_core::record::Level;
use logforth_core::record::Record;
use serde::Serialize;
use serde::ser::SerializeMap;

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
/// [`Record::key_values`] and remaining [`Context`] entries are placed in the flattened
/// top-level `jsonPayload` by default, or routed to `logging.googleapis.com/labels` as JSON strings
/// when their keys are registered via [`GoogleCloudLoggingLayout::label_keys`]. Explicit
/// [`Record::key_values`] override colliding [`Context`] entries. Avoid reusing special
/// top-level keys (`severity`, `timestamp`, `message`, or `logging.googleapis.com/*`) for custom
/// payload fields.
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

enum TraceSlot<const N: usize> {
    Unset,
    Valid([u8; N]),
    Fallback(ValueOwned),
}

impl<const N: usize> TraceSlot<N> {
    fn capture(value: ValueView<'_>, bytes: Option<[u8; N]>) -> Self {
        match bytes {
            Some(bytes) => Self::Valid(bytes),
            None => Self::Fallback(value.to_owned()),
        }
    }

    fn as_fallback(&self) -> Option<FieldValue<'_>> {
        let value = match self {
            Self::Unset => return None,
            Self::Valid(bytes) => {
                ValueView::BorrowedStr(std::str::from_utf8(bytes).expect("validated hex"))
            }
            Self::Fallback(value) => value.view(),
        };
        Some(FieldValue::Borrowed(value))
    }
}

fn valid_id(value: ValueView<'_>, digits: usize) -> Option<&str> {
    value.to_str().filter(|s| {
        s.len() == digits
            && s.bytes().all(|b| b.is_ascii_hexdigit())
            && s.bytes().any(|b| b != b'0')
    })
}

fn copy_id<const N: usize>(value: ValueView<'_>) -> Option<[u8; N]> {
    valid_id(value, N)?.as_bytes().try_into().ok()
}

fn copy_trace_flags(value: ValueView<'_>) -> Option<[u8; 2]> {
    let bytes: [u8; 2] = value.to_str()?.as_bytes().try_into().ok()?;
    bytes.iter().all(u8::is_ascii_hexdigit).then_some(bytes)
}

fn is_trace_sampled(flags: &[u8; 2]) -> bool {
    let hex = std::str::from_utf8(flags).expect("validated hex flags");
    u8::from_str_radix(hex, 16).expect("validated hex flags") & 1 != 0
}

struct TracePath<'a> {
    project_id: &'a str,
    trace_id: &'a str,
}

impl Serialize for TracePath<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&format_args!(
            "projects/{}/traces/{}",
            self.project_id, self.trace_id
        ))
    }
}

enum FieldValue<'a> {
    Borrowed(ValueView<'a>),
    Owned(ValueOwned),
}

impl FieldValue<'_> {
    fn view(&self) -> ValueView<'_> {
        match self {
            Self::Borrowed(value) => *value,
            Self::Owned(value) => value.view(),
        }
    }
}

impl Serialize for FieldValue<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.view().serialize(serializer)
    }
}

struct LabelMap<'a>(BTreeMap<Cow<'a, str>, FieldValue<'a>>);

impl LabelMap<'_> {
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Serialize for LabelMap<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, value) in &self.0 {
            map.serialize_entry(key, &LabelValue(value.view()))?;
        }
        map.end()
    }
}

struct LabelValue<'a>(ValueView<'a>);

impl Serialize for LabelValue<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0.to_str() {
            Some(s) => serializer.serialize_str(s),
            None => serializer.collect_str(&self.0),
        }
    }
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

#[derive(Serialize)]
struct RecordLine<'a> {
    #[serde(flatten)]
    extra_fields: BTreeMap<Cow<'a, str>, FieldValue<'a>>,
    severity: &'a str,
    timestamp: jiff::Timestamp,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<std::fmt::Arguments<'a>>,
    #[serde(skip_serializing_if = "LabelMap::is_empty")]
    #[serde(rename = "logging.googleapis.com/labels")]
    labels: LabelMap<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "logging.googleapis.com/trace")]
    trace: Option<TracePath<'a>>,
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

        let mut ctx_trace = TraceSlot::Unset;
        let mut ctx_span = TraceSlot::Unset;
        let mut ctx_flags = TraceSlot::Unset;
        let mut labels = BTreeMap::new();
        let mut payload_fields = BTreeMap::new();
        let mut route = |key, value| {
            let key: Cow<'_, str> = key;
            if self.label_keys.contains(key.as_ref()) {
                labels.insert(key, value);
            } else {
                payload_fields.insert(key, value);
            }
        };

        ctx.visit(&mut |key: KeyView, value: ValueView| {
            match (self.trace_project_id.is_some(), key.as_str()) {
                (true, KEY_TRACE_ID) => ctx_trace = TraceSlot::capture(value, copy_id::<32>(value)),
                (true, KEY_SPAN_ID) => ctx_span = TraceSlot::capture(value, copy_id::<16>(value)),
                (true, KEY_TRACE_FLAGS) => {
                    ctx_flags = TraceSlot::capture(value, copy_trace_flags(value));
                }
                _ => route(key.to_cow(), FieldValue::Owned(value.to_owned())),
            }
            Ok(())
        })?;

        let mut trace = None;
        let mut span_id = None;
        let mut trace_sampled = None;
        if let (Some(project_id), TraceSlot::Valid(id)) = (&self.trace_project_id, &ctx_trace) {
            trace = Some(TracePath {
                project_id,
                trace_id: std::str::from_utf8(id).expect("validated hex trace ID"),
            });
            match &ctx_span {
                TraceSlot::Valid(span) => {
                    span_id = Some(std::str::from_utf8(span).expect("validated hex span ID"));
                }
                TraceSlot::Fallback(value) => {
                    route(
                        Cow::Borrowed(KEY_SPAN_ID),
                        FieldValue::Borrowed(value.view()),
                    );
                }
                TraceSlot::Unset => {}
            }
            match &ctx_flags {
                TraceSlot::Valid(flags) => trace_sampled = Some(is_trace_sampled(flags)),
                TraceSlot::Fallback(value) => {
                    route(
                        Cow::Borrowed(KEY_TRACE_FLAGS),
                        FieldValue::Borrowed(value.view()),
                    );
                }
                TraceSlot::Unset => {}
            }
        } else {
            for (key, value) in [
                (KEY_TRACE_ID, ctx_trace.as_fallback()),
                (KEY_SPAN_ID, ctx_span.as_fallback()),
                (KEY_TRACE_FLAGS, ctx_flags.as_fallback()),
            ] {
                if let Some(value) = value {
                    route(Cow::Borrowed(key), value);
                }
            }
        }

        for (key, value) in record.key_values() {
            route(Cow::Borrowed(key.as_str()), FieldValue::Borrowed(value));
        }

        let source_location = match (record.file(), record.line(), record.module_path()) {
            (None, None, None) => None,
            (file, line, function) => Some(SourceLocation {
                file,
                line,
                function,
            }),
        };

        let record_line = RecordLine {
            extra_fields: payload_fields,
            timestamp,
            severity: level_to_gcp_severity(record.level()),
            message: record.message(),
            labels: LabelMap(labels),
            trace,
            span_id,
            trace_sampled,
            source_location,
        };

        serde_json::to_writer(&mut *buf, &record_line)
            .map_err(|err| Error::new("failed to serialize log record").with_source(err))
    }
}
