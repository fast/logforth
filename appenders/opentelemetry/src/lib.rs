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
//! [`SdkLogRecord`](opentelemetry_sdk::logs::SdkLogRecord) and batches exports through any
//! [`LogExporter`]:
//! - `timestamp` is set from [`Record::time`] (event creation time) and `observed_timestamp` is set
//!   from [`SystemTime::now`] when appended;
//! - `severity_number` and `severity_text` map 1-to-1 across all 24 OpenTelemetry-aligned [`Level`]
//!   variants;
//! - `body` defaults to the formatted [`Record::payload`] string (omitted when empty), or uses
//!   custom bytes/values produced by [`MakeBody`] (such as [`MakeBodyLayout`]);
//! - `module_path`, `file`, `line`, and `column` are attached as attributes when present;
//! - [`Record::key_values`] and [`Diagnostic`] entries are mapped to typed [`AnyValue`] attributes,
//!   with explicit record key-values taking precedence over diagnostics;
//! - [`Diagnostic`] `"trace_id"` (32-digit non-zero hex) and `"span_id"` (16-digit non-zero hex),
//!   plus optional boolean `"sampled"`, populate [`LogRecord::set_trace_context`].
//!
//! [`opentelemetry`] and [`opentelemetry_sdk`] are re-exported at the crate root. Call
//! [`Logger::flush`](logforth_core::Logger::flush) before process exit when storing a logger in a
//! `static` so pending batches are flushed.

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
use logforth_core::kv::KeyView;
use logforth_core::kv::ValueView;
use logforth_core::record::Level;
use logforth_core::record::Record;
use opentelemetry::InstrumentationScope;
use opentelemetry::Key;
use opentelemetry::KeyValue;
use opentelemetry::SpanId;
use opentelemetry::TraceFlags;
use opentelemetry::TraceId;
use opentelemetry::logs::AnyValue;
use opentelemetry::logs::LogRecord;
use opentelemetry::logs::Logger;
use opentelemetry::logs::LoggerProvider;
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::logs::LogExporter;
use opentelemetry_sdk::logs::LoggerProviderBuilder;
use opentelemetry_sdk::logs::SdkLoggerProvider;

// Keep synchronized with "Appendix: Key-Value Naming Conventions" in DESIGN.md.
const KEY_TRACE_ID: &str = "trace_id";
const KEY_SPAN_ID: &str = "span_id";
const KEY_SAMPLED: &str = "sampled";

/// A builder to configure and create an [`OpentelemetryLog`] appender.
#[derive(Debug)]
pub struct OpentelemetryLogBuilder {
    scope: InstrumentationScope,
    provider_builder: LoggerProviderBuilder,
    labels: Vec<(Cow<'static, str>, Cow<'static, str>)>,
    make_body: Option<Box<dyn MakeBody>>,
}

impl OpentelemetryLogBuilder {
    /// Creates a new [`OpentelemetryLogBuilder`] backed by a batch processor over `log_exporter`.
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_append_opentelemetry::OpentelemetryLogBuilder;
    /// use opentelemetry_otlp::LogExporter;
    /// use opentelemetry_otlp::WithExportConfig;
    ///
    /// let log_exporter = LogExporter::builder()
    ///     .with_http()
    ///     .with_endpoint("http://localhost:4317")
    ///     .build()
    ///     .unwrap();
    /// let builder = OpentelemetryLogBuilder::new("my_service", log_exporter);
    /// ```
    pub fn new(name: impl Into<String>, log_exporter: impl LogExporter + 'static) -> Self {
        OpentelemetryLogBuilder {
            scope: InstrumentationScope::builder(name.into()).build(),
            provider_builder: SdkLoggerProvider::builder().with_batch_exporter(log_exporter),
            labels: vec![],
            make_body: None,
        }
    }

    /// Replaces the instrumentation scope initially created from the builder's name.
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_append_opentelemetry::OpentelemetryLogBuilder;
    /// use opentelemetry::InstrumentationScope;
    /// use opentelemetry_otlp::LogExporter;
    ///
    /// let exporter = LogExporter::builder().with_http().build().unwrap();
    /// let scope = InstrumentationScope::builder("billing")
    ///     .with_version("1.2")
    ///     .build();
    /// let appender = OpentelemetryLogBuilder::new("my_service", exporter)
    ///     .scope(scope)
    ///     .build();
    /// ```
    pub fn scope(mut self, scope: InstrumentationScope) -> Self {
        self.scope = scope;
        self
    }

    /// Adds a label to the logs.
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_append_opentelemetry::OpentelemetryLogBuilder;
    /// use opentelemetry_otlp::LogExporter;
    /// use opentelemetry_otlp::WithExportConfig;
    ///
    /// let log_exporter = LogExporter::builder()
    ///     .with_http()
    ///     .with_endpoint("http://localhost:4317")
    ///     .build()
    ///     .unwrap();
    /// let builder = OpentelemetryLogBuilder::new("my_service", log_exporter);
    /// builder.label("env", "production");
    /// ```
    pub fn label(
        mut self,
        key: impl Into<Cow<'static, str>>,
        value: impl Into<Cow<'static, str>>,
    ) -> Self {
        self.labels.push((key.into(), value.into()));
        self
    }

    /// Adds multiple labels to the logs.
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_append_opentelemetry::OpentelemetryLogBuilder;
    /// use opentelemetry_otlp::LogExporter;
    /// use opentelemetry_otlp::WithExportConfig;
    ///
    /// let log_exporter = LogExporter::builder()
    ///     .with_http()
    ///     .with_endpoint("http://localhost:4317")
    ///     .build()
    ///     .unwrap();
    /// let builder = OpentelemetryLogBuilder::new("my_service", log_exporter);
    /// builder.labels(vec![("env", "production"), ("version", "1.0")]);
    /// ```
    pub fn labels<K, V>(mut self, labels: impl IntoIterator<Item = (K, V)>) -> Self
    where
        K: Into<Cow<'static, str>>,
        V: Into<Cow<'static, str>>,
    {
        self.labels
            .extend(labels.into_iter().map(|(k, v)| (k.into(), v.into())));
        self
    }

    /// Configures a custom [`MakeBody`] implementation to construct the [`AnyValue`] body of each
    /// log record.
    ///
    /// By default, [`OpentelemetryLog`] formats [`Record::payload`] as [`AnyValue::String`].
    /// A [`MakeBody`] implementation can produce any [`AnyValue`] variant (scalars, strings,
    /// bytes, lists, or maps) from the [`Record`] and active [`Diagnostic`]s. The built-in
    /// [`MakeBodyLayout`] adapter wraps the `Vec<u8>` output of a [`Layout`] as
    /// [`AnyValue::Bytes`] (OTLP `bytes_value`).
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_append_opentelemetry::MakeBodyLayout;
    /// use logforth_append_opentelemetry::OpentelemetryLogBuilder;
    /// use logforth_layout_json::JsonLayout;
    /// use opentelemetry_otlp::LogExporter;
    /// use opentelemetry_otlp::WithExportConfig;
    ///
    /// let log_exporter = LogExporter::builder()
    ///     .with_http()
    ///     .with_endpoint("http://localhost:4317")
    ///     .build()
    ///     .unwrap();
    /// let builder = OpentelemetryLogBuilder::new("my_service", log_exporter);
    /// builder.make_body(MakeBodyLayout::new(JsonLayout::default()));
    /// ```
    pub fn make_body(mut self, make_body: impl Into<Box<dyn MakeBody>>) -> Self {
        self.make_body = Some(make_body.into());
        self
    }

    /// Builds the [`OpentelemetryLog`] appender.
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_append_opentelemetry::OpentelemetryLogBuilder;
    /// use opentelemetry_otlp::LogExporter;
    /// use opentelemetry_otlp::WithExportConfig;
    ///
    /// let log_exporter = LogExporter::builder()
    ///     .with_http()
    ///     .with_endpoint("http://localhost:4317")
    ///     .build()
    ///     .unwrap();
    /// let builder = OpentelemetryLogBuilder::new("my_service", log_exporter);
    /// let otlp_appender = builder.build();
    /// ```
    pub fn build(self) -> OpentelemetryLog {
        let OpentelemetryLogBuilder {
            scope,
            provider_builder,
            labels,
            make_body,
        } = self;

        let resource = Resource::builder()
            .with_attributes(
                labels
                    .into_iter()
                    .map(|(key, value)| KeyValue::new(key, value)),
            )
            .build();

        let provider = provider_builder.with_resource(resource).build();
        let logger = provider.logger_with_scope(scope);

        OpentelemetryLog {
            make_body,
            logger,
            provider,
            owned_provider: true,
        }
    }
}

/// An appender that sends log records to OpenTelemetry.
///
/// # Examples
///
/// ```
/// use logforth_append_opentelemetry::OpentelemetryLogBuilder;
/// use opentelemetry_otlp::LogExporter;
/// use opentelemetry_otlp::WithExportConfig;
///
/// let log_exporter = LogExporter::builder()
///     .with_http()
///     .with_endpoint("http://localhost:4317")
///     .build()
///     .unwrap();
/// let otlp_appender = OpentelemetryLogBuilder::new("service_name", log_exporter).build();
/// ```
#[derive(Debug)]
pub struct OpentelemetryLog {
    make_body: Option<Box<dyn MakeBody>>,
    logger: opentelemetry_sdk::logs::SdkLogger,
    provider: SdkLoggerProvider,
    owned_provider: bool,
}

impl OpentelemetryLog {
    /// Creates an appender that emits records under `scope` through a shared provider.
    ///
    /// Dropping the appender releases its references without explicitly shutting down the provider.
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_append_opentelemetry::OpentelemetryLog;
    /// use opentelemetry::InstrumentationScope;
    /// use opentelemetry_sdk::logs::SdkLoggerProvider;
    ///
    /// let provider = SdkLoggerProvider::builder().build();
    /// let scope = InstrumentationScope::builder("my_service").build();
    /// let appender = OpentelemetryLog::from_provider(provider.clone(), scope);
    /// drop(appender);
    /// provider.shutdown().unwrap();
    /// ```
    pub fn from_provider(provider: SdkLoggerProvider, scope: InstrumentationScope) -> Self {
        let logger = provider.logger_with_scope(scope);
        OpentelemetryLog {
            make_body: None,
            logger,
            provider,
            owned_provider: false,
        }
    }

    /// Sets how the appender constructs each log record's body.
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
    /// let scope = InstrumentationScope::builder("my_service").build();
    /// let appender = OpentelemetryLog::from_provider(provider, scope)
    ///     .with_make_body(MakeBodyLayout::new(JsonLayout::default()));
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

        if let Some(module_path) = record.module_path_static() {
            log_record.add_attribute("module_path", module_path);
        } else if let Some(module_path) = record.module_path() {
            log_record.add_attribute("module_path", module_path.to_owned());
        }

        if let Some(file) = record.file_static() {
            log_record.add_attribute("file", file);
        } else if let Some(file) = record.file() {
            log_record.add_attribute("file", file.to_owned());
        }

        if let Some(line) = record.line() {
            log_record.add_attribute("line", line);
        }

        if let Some(column) = record.column() {
            log_record.add_attribute("column", column);
        }

        let trace_context = extract_trace_context(diags)?;
        if let Some((trace_id, span_id, flags)) = trace_context {
            log_record.set_trace_context(trace_id, span_id, flags);
        }

        let kvs = record.key_values();
        for (key, value) in kvs {
            log_record.add_attribute(key_to_key(key), value_to_any_value(value));
        }
        diags.visit(&mut |key: KeyView, value: ValueView| {
            let consumed = match key.as_str() {
                KEY_TRACE_ID | KEY_SPAN_ID => trace_context.is_some(),
                KEY_SAMPLED => matches!(trace_context, Some((_, _, Some(_)))),
                _ => false,
            };
            if kvs.get(key.as_str()).is_some() || consumed {
                return Ok(());
            }
            log_record.add_attribute(key_to_key(key), value_to_any_value(value));
            Ok(())
        })?;

        self.logger.emit(log_record);
        Ok(())
    }

    fn flush(&self) -> Result<(), Error> {
        self.provider
            .force_flush()
            .map_err(|err| Error::new("failed to flush records").with_source(err))
    }
}

impl Drop for OpentelemetryLog {
    fn drop(&mut self) {
        // Shared providers shut down via the caller or when the last SDK provider reference drops.
        if self.owned_provider {
            let _ = self.provider.shutdown();
        }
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

/// Custom strategy for constructing the [`AnyValue`] body of an OpenTelemetry log record.
///
/// Implement [`MakeBody`] to build any [`AnyValue`] variant from a [`Record`] and active
/// [`Diagnostic`]s. The body can hold structured [`AnyValue::Map`] or [`AnyValue::ListAny`]
/// values, custom [`AnyValue::String`] text, scalars, or binary payloads.
///
/// Because [`Layout::format`] writes raw bytes into a `Vec<u8>`, the built-in [`MakeBodyLayout`]
/// adapter emits [`AnyValue::Bytes`] (OTLP `bytes_value`), which backends such as Grafana Loki
/// often display as Base64. To emit the UTF-8 output of a [`Layout`] as [`AnyValue::String`],
/// implement [`MakeBody`] directly as shown in the example.
///
/// # Examples
///
/// ```
/// use logforth_append_opentelemetry::MakeBody;
/// use logforth_append_opentelemetry::OpentelemetryLogBuilder;
/// use logforth_append_opentelemetry::opentelemetry::logs::AnyValue;
/// use logforth_core::Diagnostic;
/// use logforth_core::Error;
/// use logforth_core::Layout;
/// use logforth_core::record::Record;
/// use logforth_layout_json::JsonLayout;
/// use opentelemetry_otlp::LogExporter;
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
/// let log_exporter = LogExporter::builder().with_http().build().unwrap();
/// OpentelemetryLogBuilder::new("my_service", log_exporter)
///     .make_body(MakeStringBody(JsonLayout::default()));
/// ```
pub trait MakeBody: fmt::Debug + Send + Sync + 'static {
    /// Constructs the [`AnyValue`] body for `record` with active `diags`.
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

/// A [`MakeBody`] adapter that formats records with a [`Layout`] into [`AnyValue::Bytes`].
///
/// [`Layout::format`] writes raw bytes into a `Vec<u8>`. [`MakeBodyLayout`] wraps that buffer
/// directly as [`AnyValue::Bytes`] (OTLP `bytes_value`) without UTF-8 conversion. Backends such
/// as Grafana Loki often display these bytes as Base64. Implement [`MakeBody`] directly to
/// return [`AnyValue::String`] or structured [`AnyValue`] variants.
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
