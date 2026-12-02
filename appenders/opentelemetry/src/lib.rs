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

//! OpenTelemetry Logs integration for Logforth.
//!
//! [`OpentelemetryLog`] converts each Logforth [`Record`] into an OpenTelemetry
//! [`SdkLogRecord`](opentelemetry_sdk::logs::SdkLogRecord) and exports records through an
//! [`SdkLoggerProvider`]:
//! - `timestamp` is set from [`Record::time`] (event creation time) and `observed_timestamp` is set
//!   from [`SystemTime::now`] when appended;
//! - `severity_number` and `severity_text` map 1-to-1 across all 24 OpenTelemetry-aligned [`Level`]
//!   variants;
//! - `body` defaults to the formatted [`Record::payload`] string (omitted when empty), or uses
//!   custom bytes/values produced by [`MakeBody`] (such as [`MakeBodyLayout`]);
//! - `module_path`, `file`, `line`, and `column` are attached as attributes when present;
//! - [`Record::key_values`] and [`Diagnostic`] entries are mapped to typed [`AnyValue`] attributes,
//!   with each key emitted once. Explicit record key-values take precedence over diagnostics, and
//!   diagnostics take precedence over source location. Within each source, the last entry wins;
//! - [`Diagnostic`] `"trace_id"` (32-digit non-zero hex) and `"span_id"` (16-digit non-zero hex),
//!   plus optional boolean `"sampled"`, populate [`LogRecord::set_trace_context`].
//!
//! Build an [`SdkLoggerProvider`] with `with_batch_exporter`, `with_simple_exporter`, or a custom
//! [`LogProcessor`](opentelemetry_sdk::logs::LogProcessor). Use [`Resource`](opentelemetry_sdk::Resource)
//! to describe the service. To share one pipeline across channels, pass a provider clone and a
//! distinct [`InstrumentationScope`] to each [`OpentelemetryLog::new`] call. The provider shuts
//! down when its last reference drops. For a [`Logger`][logforth_core::Logger] stored in a
//! `static`, retain a provider clone and call [`SdkLoggerProvider::shutdown`] before exit.
//!
//! This crate re-exports [`opentelemetry`] and [`opentelemetry_sdk`] at its root.

#![cfg_attr(docsrs, feature(doc_cfg))]
#![deny(missing_docs)]

pub extern crate opentelemetry;
pub extern crate opentelemetry_sdk;

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::time::SystemTime;

use logforth_core::Diagnostic;
use logforth_core::Error;
use logforth_core::Layout;
use logforth_core::append::Append;
use logforth_core::kv::KeyValues;
use logforth_core::kv::KeyView;
use logforth_core::kv::ValueView;
use logforth_core::record::Level;
use logforth_core::record::Record;
use opentelemetry::InstrumentationScope;
use opentelemetry::Key;
use opentelemetry::SpanId;
use opentelemetry::TraceFlags;
use opentelemetry::TraceId;
use opentelemetry::logs::AnyValue;
use opentelemetry::logs::LogRecord;
use opentelemetry::logs::Logger;
use opentelemetry::logs::LoggerProvider;
use opentelemetry_sdk::logs::SdkLoggerProvider;

// Keep synchronized with "Appendix: Key-Value Naming Conventions" in DESIGN.md.
const KEY_TRACE_ID: &str = "trace_id";
const KEY_SPAN_ID: &str = "span_id";
const KEY_SAMPLED: &str = "sampled";

const LOC_MODULE_PATH: u8 = 1;
const LOC_FILE: u8 = 2;
const LOC_LINE: u8 = 4;
const LOC_COLUMN: u8 = 8;

/// An appender that sends log records to OpenTelemetry.
///
/// # Examples
///
/// ```
/// use logforth_append_opentelemetry::OpentelemetryLog;
/// use opentelemetry::InstrumentationScope;
/// use opentelemetry_otlp::LogExporter;
/// use opentelemetry_sdk::logs::SdkLoggerProvider;
///
/// let exporter = LogExporter::builder().with_http().build().unwrap();
/// let provider = SdkLoggerProvider::builder()
///     .with_batch_exporter(exporter)
///     .build();
/// let appender = OpentelemetryLog::new(
///     InstrumentationScope::builder("my_service").build(),
///     provider,
/// );
/// ```
#[derive(Debug)]
pub struct OpentelemetryLog {
    make_body: Option<Box<dyn MakeBody>>,
    logger: opentelemetry_sdk::logs::SdkLogger,
    provider: SdkLoggerProvider,
}

impl OpentelemetryLog {
    /// Creates an appender for the supplied instrumentation scope.
    ///
    /// Start with `InstrumentationScope::builder("name")` and optionally set metadata with
    /// `with_version`, `with_schema_url`, or `with_attributes` before calling `build`.
    /// Clone the provider to share its pipeline across channels with different scopes.
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_append_opentelemetry::OpentelemetryLog;
    /// use opentelemetry::InstrumentationScope;
    /// use opentelemetry_sdk::logs::SdkLoggerProvider;
    ///
    /// let provider = SdkLoggerProvider::builder().build();
    /// let scope = InstrumentationScope::builder("billing")
    ///     .with_version("1.2")
    ///     .build();
    /// let appender = OpentelemetryLog::new(scope, provider);
    /// ```
    pub fn new(scope: InstrumentationScope, provider: SdkLoggerProvider) -> Self {
        let logger = provider.logger_with_scope(scope);
        OpentelemetryLog {
            make_body: None,
            logger,
            provider,
        }
    }

    /// Overrides the default [`AnyValue::String`] body, which is omitted when the payload is empty.
    ///
    /// Pass a custom [`MakeBody`] or wrap a layout in [`MakeBodyLayout`].
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_append_opentelemetry::MakeBodyLayout;
    /// use logforth_append_opentelemetry::OpentelemetryLog;
    /// use logforth_layout_json::JsonLayout;
    /// use opentelemetry::InstrumentationScope;
    /// use opentelemetry_sdk::logs::SdkLoggerProvider;
    ///
    /// let provider = SdkLoggerProvider::builder().build();
    /// let appender = OpentelemetryLog::new(
    ///     InstrumentationScope::builder("my_service").build(),
    ///     provider,
    /// )
    /// .with_make_body(MakeBodyLayout::new(JsonLayout::default()));
    /// ```
    pub fn with_make_body(mut self, make_body: impl Into<Box<dyn MakeBody>>) -> Self {
        self.make_body = Some(make_body.into());
        self
    }
}

impl Append for OpentelemetryLog {
    fn append(&self, record: &Record, diags: &dyn Diagnostic) -> Result<(), Error> {
        let mut log_record = self.logger.create_log_record();
        log_record.set_timestamp(record.time());
        log_record.set_observed_timestamp(SystemTime::now());
        log_record.set_severity_number(log_level_to_otel_severity(record.level()));
        log_record.set_severity_text(record.level().name());

        if let Some(make_body) = self.make_body.as_ref() {
            log_record.set_body(make_body.create(record, diags)?);
        } else if let Some(payload) = record.payload_static() {
            if !payload.is_empty() {
                log_record.set_body(AnyValue::from(payload));
            }
        } else {
            let payload = record.payload().to_string();
            if !payload.is_empty() {
                log_record.set_body(AnyValue::from(payload));
            }
        }

        let summary = inspect_diags(diags)?;
        let kvs = record.key_values();
        let mut kv_loc_mask = 0;
        if !kvs.is_empty() {
            for (key, _) in kvs.iter() {
                kv_loc_mask |= location_bit(key.as_str());
            }
        }
        let blocked_loc = summary.loc_mask | kv_loc_mask;
        if blocked_loc & LOC_MODULE_PATH == 0 {
            if let Some(module_path) = record.module_path_static() {
                log_record.add_attribute("module_path", module_path);
            } else if let Some(module_path) = record.module_path() {
                log_record.add_attribute("module_path", module_path.to_owned());
            }
        }
        if blocked_loc & LOC_FILE == 0 {
            if let Some(file) = record.file_static() {
                log_record.add_attribute("file", file);
            } else if let Some(file) = record.file() {
                log_record.add_attribute("file", file.to_owned());
            }
        }
        if let Some(line) = record.line()
            && blocked_loc & LOC_LINE == 0
        {
            log_record.add_attribute("line", line);
        }
        if let Some(column) = record.column()
            && blocked_loc & LOC_COLUMN == 0
        {
            log_record.add_attribute("column", column);
        }

        if let Some((trace_id, span_id, flags)) = summary.trace_context {
            log_record.set_trace_context(trace_id, span_id, flags);
        }

        if kvs.len() <= 1 {
            if let Some((key, value)) = kvs.iter().next() {
                log_record.add_attribute(key_to_key(key), value_to_any_value(value));
            }
        } else {
            let mut iter = kvs.iter();
            while let Some((key, value)) = iter.next() {
                if iter
                    .clone()
                    .any(|(later, _)| later.as_str() == key.as_str())
                {
                    continue;
                }
                log_record.add_attribute(key_to_key(key), value_to_any_value(value));
            }
        }
        if summary.has_unconsumed {
            if summary.needs_dedup {
                append_dedup_diags(diags, summary.trace_context, kvs, &mut log_record)?;
            } else {
                diags.visit(&mut |key: KeyView, value: ValueView| {
                    if consumed(key.as_str(), summary.trace_context)
                        || kvs.get(key.as_str()).is_some()
                    {
                        return Ok(());
                    }
                    log_record.add_attribute(key_to_key(key), value_to_any_value(value));
                    Ok(())
                })?;
            }
        }

        self.logger.emit(log_record);
        Ok(())
    }

    fn flush(&self) -> Result<(), Error> {
        self.provider
            .force_flush()
            .map_err(|err| Error::new("failed to flush records").with_source(err))
    }
}

fn log_level_to_otel_severity(level: Level) -> opentelemetry::logs::Severity {
    match level {
        Level::Trace => opentelemetry::logs::Severity::Trace,
        Level::Trace2 => opentelemetry::logs::Severity::Trace2,
        Level::Trace3 => opentelemetry::logs::Severity::Trace3,
        Level::Trace4 => opentelemetry::logs::Severity::Trace4,
        Level::Debug => opentelemetry::logs::Severity::Debug,
        Level::Debug2 => opentelemetry::logs::Severity::Debug2,
        Level::Debug3 => opentelemetry::logs::Severity::Debug3,
        Level::Debug4 => opentelemetry::logs::Severity::Debug4,
        Level::Info => opentelemetry::logs::Severity::Info,
        Level::Info2 => opentelemetry::logs::Severity::Info2,
        Level::Info3 => opentelemetry::logs::Severity::Info3,
        Level::Info4 => opentelemetry::logs::Severity::Info4,
        Level::Warn => opentelemetry::logs::Severity::Warn,
        Level::Warn2 => opentelemetry::logs::Severity::Warn2,
        Level::Warn3 => opentelemetry::logs::Severity::Warn3,
        Level::Warn4 => opentelemetry::logs::Severity::Warn4,
        Level::Error => opentelemetry::logs::Severity::Error,
        Level::Error2 => opentelemetry::logs::Severity::Error2,
        Level::Error3 => opentelemetry::logs::Severity::Error3,
        Level::Error4 => opentelemetry::logs::Severity::Error4,
        Level::Fatal => opentelemetry::logs::Severity::Fatal,
        Level::Fatal2 => opentelemetry::logs::Severity::Fatal2,
        Level::Fatal3 => opentelemetry::logs::Severity::Fatal3,
        Level::Fatal4 => opentelemetry::logs::Severity::Fatal4,
    }
}

/// A constructor for [`SdkLogRecord`](opentelemetry_sdk::logs::SdkLogRecord) bodies as OpenTelemetry [`AnyValue`] values.
///
/// Implement [`MakeBody`] directly to emit a UTF-8 [`AnyValue::String`] from a [`Layout`] or to
/// build a structured [`AnyValue::Map`] or [`AnyValue::ListAny`]. [`MakeBodyLayout`] emits
/// [`AnyValue::Bytes`].
///
/// # Examples
///
/// ```
/// use logforth_append_opentelemetry::MakeBody;
/// use logforth_append_opentelemetry::OpentelemetryLog;
/// use logforth_append_opentelemetry::opentelemetry::logs::AnyValue;
/// use logforth_core::Diagnostic;
/// use logforth_core::Error;
/// use logforth_core::Layout;
/// use logforth_core::record::Record;
/// use logforth_layout_json::JsonLayout;
/// use opentelemetry::InstrumentationScope;
/// use opentelemetry_sdk::logs::SdkLoggerProvider;
///
/// #[derive(Debug)]
/// struct MakeStringBody<L>(L);
///
/// impl<L: Layout> MakeBody for MakeStringBody<L> {
///     fn create(&self, record: &Record, diags: &dyn Diagnostic) -> Result<AnyValue, Error> {
///         let mut bytes = Vec::new();
///         self.0.format(record, diags, &mut bytes)?;
///         let text = String::from_utf8(bytes)
///             .map_err(|err| Error::new("layout output is not valid UTF-8").with_source(err))?;
///         Ok(AnyValue::String(text.into()))
///     }
/// }
///
/// let provider = SdkLoggerProvider::builder().build();
/// OpentelemetryLog::new(
///     InstrumentationScope::builder("my_service").build(),
///     provider,
/// )
/// .with_make_body(MakeStringBody(JsonLayout::default()));
/// ```
pub trait MakeBody: fmt::Debug + Send + Sync + 'static {
    /// Constructs the [`AnyValue`] body for `record` with active `diags`.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] if constructing the body fails.
    fn create(&self, record: &Record, diags: &dyn Diagnostic) -> Result<AnyValue, Error>;
}

impl<T: MakeBody> From<T> for Box<dyn MakeBody> {
    fn from(value: T) -> Self {
        Box::new(value)
    }
}

impl<T: MakeBody + ?Sized> MakeBody for Arc<T> {
    fn create(&self, record: &Record, diags: &dyn Diagnostic) -> Result<AnyValue, Error> {
        (**self).create(record, diags)
    }
}

impl<T: MakeBody + ?Sized> MakeBody for &'static T {
    fn create(&self, record: &Record, diags: &dyn Diagnostic) -> Result<AnyValue, Error> {
        (**self).create(record, diags)
    }
}

/// A [`MakeBody`] adapter that wraps [`Layout::format`] output bytes as [`AnyValue::Bytes`].
///
/// Backends such as Grafana Loki often display this OTLP `bytes_value` as Base64.
#[derive(Debug)]
pub struct MakeBodyLayout {
    layout: Box<dyn Layout>,
}

impl MakeBodyLayout {
    /// Creates a new `MakeBodyLayout` with the given layout.
    pub fn new(layout: impl Into<Box<dyn Layout>>) -> Self {
        MakeBodyLayout {
            layout: layout.into(),
        }
    }
}

impl MakeBody for MakeBodyLayout {
    fn create(&self, record: &Record, diags: &dyn Diagnostic) -> Result<AnyValue, Error> {
        let mut body = Vec::new();
        self.layout.format(record, diags, &mut body)?;
        Ok(AnyValue::Bytes(Box::new(body)))
    }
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

type TraceContext = (TraceId, SpanId, Option<TraceFlags>);

#[derive(Clone, Copy)]
struct DiagSummary {
    trace_context: Option<TraceContext>,
    has_unconsumed: bool,
    needs_dedup: bool,
    loc_mask: u8,
}

fn location_bit(key: &str) -> u8 {
    match key {
        "module_path" => LOC_MODULE_PATH,
        "file" => LOC_FILE,
        "line" => LOC_LINE,
        "column" => LOC_COLUMN,
        _ => 0,
    }
}

fn consumed(key: &str, trace_context: Option<TraceContext>) -> bool {
    match key {
        KEY_TRACE_ID | KEY_SPAN_ID => trace_context.is_some(),
        KEY_SAMPLED => matches!(trace_context, Some((_, _, Some(_)))),
        _ => false,
    }
}

#[cold]
fn append_dedup_diags(
    diags: &dyn Diagnostic,
    trace_context: Option<TraceContext>,
    kvs: KeyValues<'_>,
    log_record: &mut impl LogRecord,
) -> Result<(), Error> {
    let mut last_idx: Vec<(Cow<'static, str>, usize)> = Vec::new();
    let mut idx = 0;
    diags.visit(&mut |key: KeyView, _: ValueView| {
        if let Some((_, last)) = last_idx.iter_mut().find(|(name, _)| name == key.as_str()) {
            *last = idx;
        } else {
            last_idx.push((key.to_cow(), idx));
        }
        idx += 1;
        Ok(())
    })?;
    idx = 0;
    diags.visit(&mut |key: KeyView, value: ValueView| {
        let cur = idx;
        idx += 1;
        if !consumed(key.as_str(), trace_context)
            && last_idx
                .iter()
                .any(|(name, last)| *last == cur && name == key.as_str())
            && kvs.get(key.as_str()).is_none()
        {
            log_record.add_attribute(key_to_key(key), value_to_any_value(value));
        }
        Ok(())
    })
}

fn inspect_diags(diags: &dyn Diagnostic) -> Result<DiagSummary, Error> {
    let mut trace_id = None;
    let mut span_id = None;
    let mut sampled = None;
    let mut seen = FastSeen::new();
    let mut needs_dedup = false;
    let mut loc_mask = 0;
    let mut total_count = 0usize;
    let mut trace_id_count = 0;
    let mut span_id_count = 0;
    let mut sampled_count = 0;
    diags.visit(&mut |key: KeyView, value: ValueView| {
        total_count += 1;
        if !needs_dedup && !seen.insert_unique(key) {
            needs_dedup = true;
        }
        match key.as_str() {
            KEY_TRACE_ID => {
                trace_id_count += 1;
                trace_id = parse_trace_id(value);
            }
            KEY_SPAN_ID => {
                span_id_count += 1;
                span_id = parse_span_id(value);
            }
            KEY_SAMPLED => {
                sampled_count += 1;
                sampled = value.to_bool();
            }
            key => loc_mask |= location_bit(key),
        }
        Ok(())
    })?;
    let trace_context = trace_id.zip(span_id).map(|(trace_id, span_id)| {
        let flags = sampled.map(|flag| {
            if flag {
                TraceFlags::SAMPLED
            } else {
                TraceFlags::NOT_SAMPLED
            }
        });
        (trace_id, span_id, flags)
    });
    let consumed_count = match trace_context {
        None => 0,
        Some((_, _, None)) => trace_id_count + span_id_count,
        Some((_, _, Some(_))) => trace_id_count + span_id_count + sampled_count,
    };
    Ok(DiagSummary {
        trace_context,
        has_unconsumed: total_count > consumed_count,
        needs_dedup,
        loc_mask,
    })
}

fn parse_trace_id(value: ValueView<'_>) -> Option<TraceId> {
    let s = value.to_str()?;
    if s.len() != 32 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    TraceId::from_hex(s)
        .ok()
        .filter(|id| *id != TraceId::INVALID)
}

fn parse_span_id(value: ValueView<'_>) -> Option<SpanId> {
    let s = value.to_str()?;
    if s.len() != 16 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    SpanId::from_hex(s).ok().filter(|id| *id != SpanId::INVALID)
}

fn key_to_key(key: KeyView) -> Key {
    Key::from(key.to_cow())
}

fn value_to_any_value(value: ValueView) -> AnyValue {
    match value {
        // TODO(@tisonkun): see https://github.com/open-telemetry/opentelemetry-rust/issues/1917
        ValueView::None => AnyValue::String("null".into()),
        ValueView::BorrowedStr(v) => AnyValue::String(v.to_string().into()),
        ValueView::StaticStr(v) => AnyValue::String(v.into()),
        ValueView::Bytes(v) => AnyValue::Bytes(Box::new(v.to_vec())),
        ValueView::Char(v) => AnyValue::String(v.to_string().into()),
        ValueView::Debug(v) => AnyValue::String(v.to_string().into()),
        ValueView::Display(v) => AnyValue::String(v.to_string().into()),
        ValueView::Bool(v) => AnyValue::Boolean(v),
        ValueView::I64(v) => AnyValue::Int(v),
        ValueView::F64(v) => AnyValue::Double(v),
        // the following three integer transforms follow what `opentelemetry-appender-log` does:
        // https://github.com/open-telemetry/opentelemetry-rust/blob/f7b0dd99/opentelemetry-appender-log/src/lib.rs#L259-L287
        ValueView::U64(v) => {
            if let Ok(i) = i64::try_from(v) {
                AnyValue::Int(i)
            } else {
                AnyValue::String(v.to_string().into())
            }
        }
        ValueView::I128(v) => {
            if let Ok(i) = i64::try_from(v) {
                AnyValue::Int(i)
            } else {
                AnyValue::String(v.to_string().into())
            }
        }
        ValueView::U128(v) => {
            if let Ok(i) = i64::try_from(v) {
                AnyValue::Int(i)
            } else {
                AnyValue::String(v.to_string().into())
            }
        }
        ValueView::List(v) => {
            let mut l = Vec::new();
            for item in v.iter() {
                l.push(value_to_any_value(item));
            }
            AnyValue::ListAny(Box::new(l))
        }
        ValueView::Map(v) => {
            let mut m = HashMap::new();
            for (k, v) in v.iter() {
                m.insert(key_to_key(k), value_to_any_value(v));
            }
            AnyValue::Map(Box::new(m))
        }
        v => AnyValue::String(v.to_string().into()),
    }
}
