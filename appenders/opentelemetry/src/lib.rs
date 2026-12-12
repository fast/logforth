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
//! [`OpentelemetryLog`] sends each [`Record`] to its [`SdkLoggerProvider`] as an [`SdkLogRecord`].
//!
//! - `timestamp` records the event time from [`Record::time`]. `observed_timestamp` records when
//!   the appender observes the event.
//! - `severity_number` and `severity_text` carry the OpenTelemetry severity and name for each of
//!   the 24 [`Level`] variants.
//! - A nonempty static string under `"event_name"` in [`Record::key_values`] supplies the native
//!   `EventName` via [`LogRecord::set_event_name`]. Other values remain attributes.
//! - `body` contains the formatted [`Record::payload`] as a string when nonempty. A custom
//!   [`MakeBody`] supplies its own [`AnyValue`], such as the bytes produced by [`MakeBodyLayout`].
//! - `trace_context` comes from [`Diagnostic`] entries when both `trace_id` and `span_id` are
//!   nonzero hexadecimal IDs of 32 and 16 digits respectively. An optional boolean `sampled` sets
//!   the trace flags. Unconsumed entries remain available as attributes.
//! - `attributes` begin with the available source location fields (`code.module.name` from
//!   [`Record::module_path`], `code.file.path`, `code.line.number`, and `code.column.number`),
//!   followed by diagnostic entries and then [`Record::key_values`]. By default only the last
//!   occurrence of each key survives, in its original position.
//!   [`OpentelemetryLog::allow_duplicate_keys`] retains every occurrence.
//!
//! Attribute values map to typed [`AnyValue`] variants for strings, booleans, bytes, floating-point
//! numbers, and integers that fit in `i64`. Lists and maps convert recursively. Larger integers,
//! characters, and formatted values become strings, and an absent value becomes the string
//! `"null"`.
//!
//! Build an [`SdkLoggerProvider`] with `with_batch_exporter`, `with_simple_exporter`, or a custom
//! [`LogProcessor`](opentelemetry_sdk::logs::LogProcessor). Use [`Resource`](opentelemetry_sdk::Resource)
//! to describe the service. To share one pipeline across channels, pass a provider clone and a
//! distinct [`InstrumentationScope`] to each [`OpentelemetryLog::new`] call. The provider shuts
//! down when its last reference drops. For a [`Logger`][logforth_core::Logger] stored in a
//! `static`, retain a provider clone and call [`SdkLoggerProvider::shutdown`] before exit.
//!
//! This crate re-exports [`opentelemetry`] and [`opentelemetry_sdk`] at its root.
//!
//! # Examples
//!
//! ```no_run
//! use logforth_append_opentelemetry::OpentelemetryLog;
//! use logforth_core::LoggerBuilder;
//! use opentelemetry::InstrumentationScope;
//! use opentelemetry_otlp::LogExporter;
//! use opentelemetry_sdk::logs::SdkLoggerProvider;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let exporter = LogExporter::builder().with_http().build()?;
//! let provider = SdkLoggerProvider::builder()
//!     .with_batch_exporter(exporter)
//!     .build();
//! let scope = InstrumentationScope::builder("my_service").build();
//! let appender = OpentelemetryLog::new(scope, provider.clone());
//! let logger = LoggerBuilder::new().append(appender).build();
//!
//! logforth_core::info!(logger, "service started");
//! // Retaining the provider lets main flush and shut down the batch exporter before exit,
//! // even when the logger lives in a static.
//! provider.shutdown()?;
//! # Ok(())
//! # }
//! ```

#![cfg_attr(docsrs, feature(doc_cfg))]
#![deny(missing_docs)]

pub extern crate opentelemetry;
pub extern crate opentelemetry_sdk;

use std::collections::HashMap;
use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;
use std::time::SystemTime;

use logforth_core::append::Append;
use logforth_core::diagnostic::Diagnostic;
use logforth_core::error::Error;
use logforth_core::kv::KeyView;
use logforth_core::kv::ValueView;
use logforth_core::layout::Layout;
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
use opentelemetry_sdk::logs::SdkLogRecord;
use opentelemetry_sdk::logs::SdkLogger;
use opentelemetry_sdk::logs::SdkLoggerProvider;

// Rust compile-time callsites expose only `module_path!()` without a function name.
// `code.module.name` is proposed in https://github.com/open-telemetry/semantic-conventions/issues/4440.
const ATTR_CODE_MODULE_NAME: &str = "code.module.name";
const ATTR_CODE_FILE_PATH: &str = "code.file.path";
const ATTR_CODE_LINE_NUMBER: &str = "code.line.number";
const ATTR_CODE_COLUMN_NUMBER: &str = "code.column.number";

// Keep synchronized with "Appendix: Key-Value Naming Conventions" in DESIGN.md.
const KEY_EVENT_NAME: &str = "event_name";
const KEY_TRACE_ID: &str = "trace_id";
const KEY_SPAN_ID: &str = "span_id";
const KEY_SAMPLED: &str = "sampled";

/// An appender that sends log records to OpenTelemetry.
///
/// Use `["event_name" = "order.created"]` in a logging macro to set the native event name.
/// String literals and [`kv::static_str`][logforth_core::kv::static_str] preserve static string
/// provenance across `Async` delivery. The appender omits the extracted key from attributes.
///
/// Retain a provider clone and call [`SdkLoggerProvider::shutdown`] before exit to flush pending
/// records, especially when the [`Logger`][logforth_core::Logger] is stored in a `static`.
///
/// # Examples
///
/// ```no_run
/// use logforth_append_opentelemetry::OpentelemetryLog;
/// use logforth_core::LoggerBuilder;
/// use opentelemetry::InstrumentationScope;
/// use opentelemetry_otlp::LogExporter;
/// use opentelemetry_sdk::logs::SdkLoggerProvider;
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let exporter = LogExporter::builder().with_http().build()?;
/// let provider = SdkLoggerProvider::builder()
///     .with_batch_exporter(exporter)
///     .build();
/// let scope = InstrumentationScope::builder("my_service").build();
/// let appender = OpentelemetryLog::new(scope, provider.clone());
/// let logger = LoggerBuilder::new().append(appender).build();
///
/// logforth_core::info!(logger, "service started");
/// provider.shutdown()?;
/// # Ok(())
/// # }
/// ```
#[derive(Debug)]
pub struct OpentelemetryLog {
    logger: SdkLogger,
    make_body: Option<Box<dyn MakeBody>>,
    allow_duplicate_keys: bool,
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
            logger,
            make_body: None,
            allow_duplicate_keys: false,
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
    pub fn with_make_body(mut self, make_body: impl MakeBody) -> Self {
        self.make_body = Some(Box::new(make_body));
        self
    }

    /// Emits every occurrence of each top-level attribute key in source location, diagnostic,
    /// then record order instead of keeping only the last occurrence.
    ///
    /// Enable this option only when your processor or backend accepts repeated keys.
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_append_opentelemetry::OpentelemetryLog;
    /// use opentelemetry::InstrumentationScope;
    /// use opentelemetry_sdk::logs::SdkLoggerProvider;
    ///
    /// let scope = InstrumentationScope::builder("billing").build();
    /// let provider = SdkLoggerProvider::builder().build();
    /// let appender = OpentelemetryLog::new(scope, provider).allow_duplicate_keys();
    /// ```
    pub fn allow_duplicate_keys(mut self) -> Self {
        self.allow_duplicate_keys = true;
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

        let event_name = record
            .key_values()
            .get(KEY_EVENT_NAME)
            .and_then(|v| v.to_static_str())
            .filter(|s| !s.is_empty());
        if let Some(name) = event_name {
            log_record.set_event_name(name);
        }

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

        let trace_context = extract_trace_context(diags)?;
        if let Some((trace_id, span_id, flags)) = trace_context {
            log_record.set_trace_context(trace_id, span_id, flags);
        }

        let consumed = |key: &str| match key {
            KEY_TRACE_ID | KEY_SPAN_ID => trace_context.is_some(),
            KEY_SAMPLED => matches!(trace_context, Some((_, _, Some(_)))),
            _ => false,
        };
        if self.allow_duplicate_keys {
            add_source_location(&mut log_record, record, |_| true);
            diags.visit(&mut |key: KeyView, value: ValueView| {
                if !consumed(key.as_str()) {
                    log_record.add_attribute(key_to_key(key), value_to_any_value(value));
                }
                Ok(())
            })?;
            for (key, value) in record.key_values() {
                if event_name.is_some() && key.as_str() == KEY_EVENT_NAME {
                    continue;
                }
                log_record.add_attribute(key_to_key(key), value_to_any_value(value));
            }
        } else {
            let mut attributes: Vec<(Key, Option<AnyValue>)> = Vec::new();
            diags.visit(&mut |key: KeyView, value: ValueView| {
                if !consumed(key.as_str()) {
                    attributes.push((key_to_key(key), Some(value_to_any_value(value))));
                }
                Ok(())
            })?;
            let kvs = record.key_values();
            if !kvs.is_empty() {
                attributes.reserve(kvs.len());
            }
            for (key, value) in kvs {
                if event_name.is_some() && key.as_str() == KEY_EVENT_NAME {
                    continue;
                }
                attributes.push((key_to_key(key), Some(value_to_any_value(value))));
            }

            if attributes.is_empty() {
                add_source_location(&mut log_record, record, |_| true);
            } else if attributes.len() <= 16 {
                for i in (0..attributes.len()).rev() {
                    let key = attributes[i].0.as_str();
                    if attributes[i + 1..]
                        .iter()
                        .any(|(k, v)| v.is_some() && k.as_str() == key)
                    {
                        attributes[i].1 = None;
                    }
                }
                add_source_location(&mut log_record, record, |attr| {
                    !attributes
                        .iter()
                        .any(|(k, v)| v.is_some() && k.as_str() == attr)
                });
            } else {
                let mut seen = HashSet::with_capacity(attributes.len());
                for (key, value) in attributes.iter_mut().rev() {
                    if !seen.insert(key.as_str()) {
                        *value = None;
                    }
                }
                add_source_location(&mut log_record, record, |attr| !seen.contains(attr));
            }
            for (key, value) in attributes {
                if let Some(value) = value {
                    log_record.add_attribute(key, value);
                }
            }
        }

        self.logger.emit(log_record);
        Ok(())
    }
}

fn add_source_location(
    log_record: &mut SdkLogRecord,
    record: &Record,
    mut keep: impl FnMut(&str) -> bool,
) {
    if let Some(module_path) = record.module_path_static() {
        if keep(ATTR_CODE_MODULE_NAME) {
            log_record.add_attribute(ATTR_CODE_MODULE_NAME, module_path);
        }
    } else if let Some(module_path) = record.module_path()
        && keep(ATTR_CODE_MODULE_NAME)
    {
        log_record.add_attribute(ATTR_CODE_MODULE_NAME, module_path.to_owned());
    }

    if let Some(file) = record.file_static() {
        if keep(ATTR_CODE_FILE_PATH) {
            log_record.add_attribute(ATTR_CODE_FILE_PATH, file);
        }
    } else if let Some(file) = record.file()
        && keep(ATTR_CODE_FILE_PATH)
    {
        log_record.add_attribute(ATTR_CODE_FILE_PATH, file.to_owned());
    }

    if let Some(line) = record.line()
        && keep(ATTR_CODE_LINE_NUMBER)
    {
        log_record.add_attribute(ATTR_CODE_LINE_NUMBER, line);
    }

    if let Some(column) = record.column()
        && keep(ATTR_CODE_COLUMN_NUMBER)
    {
        log_record.add_attribute(ATTR_CODE_COLUMN_NUMBER, column);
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

/// A constructor for [`SdkLogRecord`] bodies as OpenTelemetry [`AnyValue`] values.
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
/// use logforth_core::diagnostic::Diagnostic;
/// use logforth_core::error::Error;
/// use logforth_core::layout::Layout;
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

impl<T: MakeBody + ?Sized> MakeBody for Box<T> {
    fn create(&self, record: &Record, diags: &dyn Diagnostic) -> Result<AnyValue, Error> {
        (**self).create(record, diags)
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
    pub fn new(layout: impl Layout) -> Self {
        MakeBodyLayout {
            layout: Box::new(layout),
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

fn extract_trace_context(
    diags: &dyn Diagnostic,
) -> Result<Option<(TraceId, SpanId, Option<TraceFlags>)>, Error> {
    let mut trace_id = None;
    let mut span_id = None;
    let mut sampled = None;
    diags.visit(&mut |key: KeyView, value: ValueView| {
        match key.as_str() {
            KEY_TRACE_ID => trace_id = parse_trace_id(value),
            KEY_SPAN_ID => span_id = parse_span_id(value),
            KEY_SAMPLED => sampled = value.to_bool(),
            _ => {}
        }
        Ok(())
    })?;
    Ok(trace_id.zip(span_id).map(|(trace_id, span_id)| {
        let flags = sampled.map(|flag| {
            if flag {
                TraceFlags::SAMPLED
            } else {
                TraceFlags::NOT_SAMPLED
            }
        });
        (trace_id, span_id, flags)
    }))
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
        ValueView::F64(v) => AnyValue::Double(v),
        // Integer overflow follows the string fallback used by `opentelemetry-appender-log`.
        // https://github.com/open-telemetry/opentelemetry-rust/blob/f7b0dd99/opentelemetry-appender-log/src/lib.rs#L259-L287
        ValueView::I64(_) | ValueView::U64(_) | ValueView::I128(_) | ValueView::U128(_) => {
            match value.to_i64() {
                Some(i) => AnyValue::Int(i),
                None => AnyValue::String(value.to_string().into()),
            }
        }
        ValueView::List(v) => {
            let mut l = Vec::with_capacity(v.len());
            for item in v.iter() {
                l.push(value_to_any_value(item));
            }
            AnyValue::ListAny(Box::new(l))
        }
        ValueView::Map(v) => {
            let mut m = HashMap::with_capacity(v.len());
            for (k, v) in v.iter() {
                m.insert(key_to_key(k), value_to_any_value(v));
            }
            AnyValue::Map(Box::new(m))
        }
        v => AnyValue::String(v.to_string().into()),
    }
}
