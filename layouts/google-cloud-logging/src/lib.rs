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

//! Single-line JSON layout for [Google Cloud Structured Logging].
//!
//! [`GoogleCloudLoggingLayout`] implements [`Layout`] by serializing each [`Record`] and its
//! [`Diagnostic`] context as a single-line JSON object whose top-level keys match Google Cloud
//! Logging's special payload fields:
//! - `severity`: [`Record::level`] maps to one of eight Google Cloud `LogSeverity` values: `DEBUG`,
//!   `INFO`, `NOTICE`, `WARNING`, `ERROR`, `CRITICAL`, `ALERT`, or `EMERGENCY`;
//! - `timestamp`: UTC RFC 3339 timestamp derived from [`Record::time`];
//! - `message`: [`Record::payload`];
//! - `logging.googleapis.com/labels`: indexed string labels selected via
//!   [`GoogleCloudLoggingLayout::label_keys`] (omitted when empty);
//! - `logging.googleapis.com/trace`, `logging.googleapis.com/spanId`, and
//!   `logging.googleapis.com/trace_sampled`: Cloud Trace correlation fields extracted from
//!   [`Diagnostic`] context when [`GoogleCloudLoggingLayout::trace_project_id`] is configured;
//! - `logging.googleapis.com/sourceLocation`: `file`, `line`, and `function`
//!   ([`Record::module_path`]), omitted when all three are unset;
//! - all remaining structured entries from [`Diagnostic`] and [`Record::key_values`] flattened at
//!   the top level (ingested by Cloud Logging under `jsonPayload`), with [`Record::key_values`]
//!   taking precedence over colliding [`Diagnostic`] keys.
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
//!     .append(Testing::new().with_layout(layout))
//!     .build();
//!
//! logforth_core::info!(logger, ["env" = "prod", "port" = 8080], "server started");
//! ```

#![cfg_attr(docsrs, feature(doc_cfg))]
#![deny(missing_docs)]

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::collections::BTreeSet;

use logforth_core::diagnostic::Diagnostic;
use logforth_core::error::Error;
use logforth_core::kv::KeyOwned;
use logforth_core::kv::KeyView;
use logforth_core::kv::ValueOwned;
use logforth_core::kv::ValueView;
use logforth_core::layout::Layout;
use logforth_core::record::Level;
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
/// With [`GoogleCloudLoggingLayout::trace_project_id`], a [`Diagnostic`] `trace_id` becomes
/// `logging.googleapis.com/trace` in the form `projects/<project_id>/traces/<trace_id>`.
/// The optional `span_id` becomes `logging.googleapis.com/spanId`. Bit 0 of the optional
/// two-digit hexadecimal `trace_flags` string becomes `logging.googleapis.com/trace_sampled`.
/// Trace and span IDs must be non-zero ASCII hex strings of 32 and 16 digits, respectively.
///
/// [`Record::key_values`] and remaining [`Diagnostic`] entries are placed in the flattened
/// top-level `jsonPayload` by default, or routed to `logging.googleapis.com/labels` as JSON strings
/// when their keys are registered via [`GoogleCloudLoggingLayout::label_keys`]. Explicit
/// [`Record::key_values`] override colliding [`Diagnostic`] entries. Avoid reusing special
/// top-level keys (`severity`, `timestamp`, `message`, or `logging.googleapis.com/*`) for custom
/// payload fields.
///
/// # Errors
///
/// [`Layout::format`] returns an [`Error`] if [`Record::time`] falls outside `jiff::Timestamp`'s
/// representable range, if visiting [`Diagnostic`] fails, or if JSON serialization fails.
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
    /// from [`Diagnostic`] context. Bit 0 of `trace_flags` is emitted as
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

fn value_to_cow_str(value: ValueView<'_>) -> Cow<'static, str> {
    match value {
        ValueView::StaticStr(s) => Cow::Borrowed(s),
        ValueView::BorrowedStr(s) => Cow::Owned(s.to_owned()),
        _ => Cow::Owned(value.to_string()),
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

fn parse_trace_sampled(value: ValueView<'_>) -> Option<bool> {
    let s = value.to_str()?;
    if s.len() != 2 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u8::from_str_radix(s, 16)
        .ok()
        .map(|flags| (flags & 0x01) != 0)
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
    extra_fields: BTreeMap<KeyOwned, ValueOwned>,
    severity: &'a str,
    timestamp: jiff::Timestamp,
    message: std::fmt::Arguments<'a>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    #[serde(rename = "logging.googleapis.com/labels")]
    labels: BTreeMap<KeyOwned, Cow<'static, str>>,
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
    fn format(
        &self,
        record: &Record,
        diags: &dyn Diagnostic,
        buf: &mut Vec<u8>,
    ) -> Result<(), Error> {
        let timestamp = jiff::Timestamp::try_from(record.time())
            .map_err(|err| Error::new("invalid record timestamp").with_source(err))?;

        let mut labels = BTreeMap::new();
        let mut payload_fields = BTreeMap::new();
        let route = |key: KeyView,
                     value: ValueView,
                     labels: &mut BTreeMap<_, _>,
                     payload_fields: &mut BTreeMap<_, _>| {
            if self.label_keys.contains(key.as_str()) {
                labels.insert(key.to_owned(), value_to_cow_str(value));
            } else {
                payload_fields.insert(key.to_owned(), value.to_owned());
            }
        };

        let mut diag_trace = None;
        let mut diag_span = None;
        let mut trace_sampled = None;
        diags.visit(&mut |key: KeyView, value: ValueView| {
            if self.trace_project_id.is_some() {
                match key.as_str() {
                    KEY_TRACE_ID => diag_trace = copy_id::<32>(value),
                    KEY_SPAN_ID => diag_span = copy_id::<16>(value),
                    KEY_TRACE_FLAGS => trace_sampled = parse_trace_sampled(value),
                    _ => {}
                }
            }
            route(key, value, &mut labels, &mut payload_fields);
            Ok(())
        })?;

        let mut trace = None;
        let mut span_id = None;
        if let (Some(project_id), Some(id)) = (&self.trace_project_id, diag_trace) {
            let id = std::str::from_utf8(&id).expect("validated hex trace ID");
            trace = Some(format!("projects/{project_id}/traces/{id}"));
            span_id = diag_span
                .as_ref()
                .map(|span| std::str::from_utf8(span).expect("validated hex span ID"));

            let mut remove = |key: &str| {
                if self.label_keys.contains(key) {
                    labels.remove(key);
                } else {
                    payload_fields.remove(key);
                }
            };
            remove(KEY_TRACE_ID);
            if span_id.is_some() {
                remove(KEY_SPAN_ID);
            }
            if trace_sampled.is_some() {
                remove(KEY_TRACE_FLAGS);
            }
        } else {
            trace_sampled = None;
        }

        for (key, value) in record.key_values() {
            route(key, value, &mut labels, &mut payload_fields);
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
            message: record.payload(),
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
