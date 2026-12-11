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

use std::collections::HashMap;
use std::time::Duration;
use std::time::SystemTime;

use fastrace::Span;
use fastrace::collector::SpanContext;
use fastrace::collector::SpanId as FastraceSpanId;
use fastrace::collector::TraceId as FastraceTraceId;
use logforth::LoggerBuilder;
use logforth::append::Append;
use logforth::append::asynchronous::AsyncBuilder;
use logforth::append::opentelemetry::MakeBody;
use logforth::append::opentelemetry::MakeBodyLayout;
use logforth::append::opentelemetry::OpentelemetryLog;
use logforth::append::opentelemetry::opentelemetry::InstrumentationScope;
use logforth::append::opentelemetry::opentelemetry::Key;
use logforth::append::opentelemetry::opentelemetry::KeyValue;
use logforth::append::opentelemetry::opentelemetry::SpanId;
use logforth::append::opentelemetry::opentelemetry::TraceFlags;
use logforth::append::opentelemetry::opentelemetry::TraceId;
use logforth::append::opentelemetry::opentelemetry::Value as OtelValue;
use logforth::append::opentelemetry::opentelemetry::logs::AnyValue;
use logforth::append::opentelemetry::opentelemetry_sdk::logs::InMemoryLogExporter;
use logforth::append::opentelemetry::opentelemetry_sdk::logs::SdkLogRecord;
use logforth::diagnostic::Diagnostic;
use logforth::diagnostic::StaticDiagnostic;
use logforth::diagnostic::ThreadLocalDiagnostic;
use logforth::diagnostic::fastrace::FastraceDiagnostic;
use logforth::error::Error;
use logforth::kv;
use logforth::kv::KeyOwned;
use logforth::kv::Value;
use logforth::kv::ValueOwned;
use logforth::layout::json::JsonLayout;
use logforth::record::Level;
use logforth::record::Record;
use logforth::record::RecordBuilder;
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::logs::SdkLoggerProvider;

fn attrs_vec(record: &SdkLogRecord) -> Vec<(String, AnyValue)> {
    record
        .attributes_iter()
        .map(|(k, v)| (k.as_str().to_owned(), v.clone()))
        .collect()
}

#[test]
fn opentelemetry_appender_preserves_event_timestamp_maps_all_levels_and_shuts_down_on_drop() {
    let exporter = InMemoryLogExporter::default();
    let provider = SdkLoggerProvider::builder()
        .with_batch_exporter(exporter.clone())
        .with_resource(
            Resource::builder()
                .with_service_name("checkout")
                .with_attribute(KeyValue::new("deployment.environment", "staging"))
                .build(),
        )
        .build();
    let appender = OpentelemetryLog::new(
        InstrumentationScope::builder("scope-service").build(),
        provider.clone(),
    );

    let historical_time = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let before = SystemTime::now();

    let custom_record = RecordBuilder::new()
        .time(historical_time)
        .level(Level::Info3)
        .module_path_static("app::billing")
        .file_static("src/billing.rs")
        .line(Some(42))
        .column(Some(7))
        .payload(format_args!("invoice generated"))
        .build();
    appender.append(&custom_record, &()).unwrap();

    for level in Level::ALL {
        let bare = RecordBuilder::new()
            .level(level)
            .payload(format_args!("lvl"))
            .build();
        appender.append(&bare, &()).unwrap();
    }

    appender.append(&RecordBuilder::new().build(), &()).unwrap();
    let empty = "";
    appender
        .append(
            &RecordBuilder::new()
                .payload(format_args!("{empty}"))
                .build(),
            &(),
        )
        .unwrap();

    provider.force_flush().unwrap();
    let second_scope = InstrumentationScope::builder("billing").build();
    OpentelemetryLog::new(second_scope.clone(), provider.clone())
        .append(&custom_record, &())
        .unwrap();
    provider.force_flush().unwrap();
    drop(provider);
    let logs = exporter.get_emitted_logs().unwrap();
    assert_eq!(logs.len(), 1 + Level::ALL.len() + 3);
    assert_eq!(logs.last().unwrap().instrumentation, second_scope);

    let first = &logs[0];
    assert_eq!(first.instrumentation.name(), "scope-service");
    assert_eq!(
        first.resource.get(&Key::from_static_str("service.name")),
        Some(OtelValue::from("checkout"))
    );
    assert_eq!(
        first
            .resource
            .get(&Key::from_static_str("deployment.environment")),
        Some(OtelValue::from("staging"))
    );
    assert_eq!(first.record.timestamp(), Some(historical_time));
    assert!(first.record.observed_timestamp().unwrap() >= before);
    assert_eq!(
        first.record.body(),
        Some(&AnyValue::from("invoice generated"))
    );
    assert_eq!(
        attrs_vec(&first.record),
        vec![
            (
                "code.module.name".to_owned(),
                AnyValue::from("app::billing")
            ),
            (
                "code.file.path".to_owned(),
                AnyValue::from("src/billing.rs")
            ),
            ("code.line.number".to_owned(), AnyValue::Int(42)),
            ("code.column.number".to_owned(), AnyValue::Int(7)),
        ]
    );

    for (idx, level) in Level::ALL.into_iter().enumerate() {
        let emitted = &logs[1 + idx].record;
        assert_eq!(emitted.severity_number().unwrap() as u8, level as u8);
        assert_eq!(emitted.severity_text(), Some(level.name()));
        assert!(emitted.attributes_iter().next().is_none());
    }
    assert_eq!(logs[1 + Level::ALL.len()].record.body(), None);
    assert_eq!(logs[2 + Level::ALL.len()].record.body(), None);

    assert!(!exporter.is_shutdown_called());
    drop(appender);
    assert!(exporter.is_shutdown_called());
}

#[test]
fn event_name_key_extracts_static_strings_across_async_and_preserves_other_values() {
    let exporter = InMemoryLogExporter::default();
    let provider = SdkLoggerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let scope = InstrumentationScope::builder("orders").build();
    let logger = LoggerBuilder::new()
        .append(OpentelemetryLog::new(scope.clone(), provider.clone()))
        .build();
    let (appender, guard) = AsyncBuilder::new("orders")
        .append(OpentelemetryLog::new(scope, provider.clone()).allow_duplicate_keys())
        .build()
        .unwrap();
    let queued = LoggerBuilder::new().append(appender).build();

    logforth::info!(logger, ["event_name" = "order.created"]);
    logforth::info!(queued, ["event_name" = "order.created", "order_id" = 42u64]);
    guard.flush().unwrap();
    let dyn_name = String::from("order.dynamic");
    logforth::info!(logger, ["event_name" = dyn_name]);
    logforth::info!(logger, ["event_name" = ""]);

    let logs = exporter.get_emitted_logs().unwrap();
    let expected = [
        (Some("order.created"), None),
        (Some("order.created"), None),
        (None, Some(AnyValue::from("order.dynamic"))),
        (None, Some(AnyValue::from(""))),
    ];
    assert_eq!(logs.len(), expected.len());
    for (log, (name, attribute)) in logs.iter().zip(expected) {
        assert_eq!(log.record.event_name(), name);
        let mut values = log
            .record
            .attributes_iter()
            .filter(|(key, _)| key.as_str() == "event_name")
            .map(|(_, value)| value);
        assert_eq!(values.next(), attribute.as_ref());
        assert_eq!(values.next(), None);
    }
    assert!(
        logs[1]
            .record
            .attributes_iter()
            .any(|(key, value)| key.as_str() == "order_id" && *value == AnyValue::Int(42))
    );
}

#[test]
fn opentelemetry_appender_encodes_typed_attributes_and_diagnostics() {
    let exporter = InMemoryLogExporter::default();
    let provider = SdkLoggerProvider::builder()
        .with_batch_exporter(exporter.clone())
        .build();
    let appender = OpentelemetryLog::new(
        InstrumentationScope::builder("typed-scope").build(),
        provider.clone(),
    );
    let diag = StaticDiagnostic::new([("env", "from-diag"), ("region", "us-east-1")]);

    let logger = LoggerBuilder::new()
        .diagnostic(diag)
        .append(appender)
        .build();

    let nested_list = ValueOwned::list([ValueOwned::from(1i64), ValueOwned::from("two")]);
    let nested_map = ValueOwned::map([(KeyOwned::new("k"), ValueOwned::from(true))]);
    let serde = HashMap::from([("k", true)]);
    let raw_bytes: &[u8] = b"\x00\xff";
    let none_val: Option<u64> = None;

    logforth::info!(
        logger,
        [
            "env" = "from-record",
            "flag" = true,
            "small_u64" = 99u64,
            "huge_u64" = u64::MAX,
            "small_i128" = -42i128,
            "huge_i128" = i128::MAX,
            "huge_u128" = u128::MAX,
            "ratio" = 1.5f64,
            "raw" = Value::bytes(raw_bytes),
            "empty" = none_val,
            "list" = &nested_list,
            "map" = &nested_map,
            "serde" = kv::serde(&serde),
        ],
        "structured event {}",
        7
    );
    provider.force_flush().unwrap();

    let logs = exporter.get_emitted_logs().unwrap();
    assert_eq!(logs.len(), 1);
    let rec = &logs[0].record;
    assert_eq!(rec.body(), Some(&AnyValue::from("structured event 7")));

    let attrs: Vec<(String, AnyValue)> = attrs_vec(rec)
        .into_iter()
        .filter(|(k, _)| {
            !matches!(
                k.as_str(),
                "code.module.name" | "code.file.path" | "code.line.number" | "code.column.number"
            )
        })
        .collect();

    let mut expected_map = HashMap::new();
    expected_map.insert(Key::new("k"), AnyValue::Boolean(true));

    assert_eq!(
        attrs,
        vec![
            ("region".to_owned(), AnyValue::from("us-east-1")),
            ("env".to_owned(), AnyValue::from("from-record")),
            ("flag".to_owned(), AnyValue::Boolean(true)),
            ("small_u64".to_owned(), AnyValue::Int(99)),
            ("huge_u64".to_owned(), AnyValue::from(u64::MAX.to_string())),
            ("small_i128".to_owned(), AnyValue::Int(-42)),
            (
                "huge_i128".to_owned(),
                AnyValue::from(i128::MAX.to_string())
            ),
            (
                "huge_u128".to_owned(),
                AnyValue::from(u128::MAX.to_string())
            ),
            ("ratio".to_owned(), AnyValue::Double(1.5)),
            (
                "raw".to_owned(),
                AnyValue::Bytes(Box::new(vec![0x00, 0xff]))
            ),
            ("empty".to_owned(), AnyValue::from("null")),
            (
                "list".to_owned(),
                AnyValue::ListAny(Box::new(vec![AnyValue::Int(1), AnyValue::from("two")]))
            ),
            (
                "map".to_owned(),
                AnyValue::Map(Box::new(expected_map.clone()))
            ),
            ("serde".to_owned(), AnyValue::Map(Box::new(expected_map))),
        ]
    );
}

#[test]
fn opentelemetry_attribute_collisions_across_sources() {
    let exporter = InMemoryLogExporter::default();
    let provider = SdkLoggerProvider::builder()
        .with_simple_exporter(exporter.clone())
        .build();
    let appender = || {
        OpentelemetryLog::new(
            InstrumentationScope::builder("attribute-collisions").build(),
            provider.clone(),
        )
    };
    let diags = [
        StaticDiagnostic::new([("code.column.number", 20), ("code.line.number", 10)]),
        StaticDiagnostic::new([("code.column.number", 21)]),
    ];
    let fields = [
        (kv::Key::new("code.line.number"), Value::i64(30)),
        (kv::Key::new("code.line.number"), Value::i64(31)),
    ];
    let record = RecordBuilder::new()
        .line(Some(1))
        .column(Some(2))
        .key_values(&fields[..])
        .build();

    appender().append(&record, &diags).unwrap();
    appender()
        .allow_duplicate_keys()
        .append(&record, &diags)
        .unwrap();

    let logs = exporter.get_emitted_logs().unwrap();
    let line = |n| ("code.line.number".to_owned(), AnyValue::Int(n));
    let column = |n| ("code.column.number".to_owned(), AnyValue::Int(n));
    assert_eq!(attrs_vec(&logs[0].record), [column(21), line(31)]);
    assert_eq!(
        attrs_vec(&logs[1].record),
        [
            line(1),
            column(2),
            column(20),
            line(10),
            column(21),
            line(30),
            line(31)
        ]
    );

    exporter.reset();
    let mut fields = Vec::new();
    for i in 0..20i64 {
        fields.push((KeyOwned::new(format!("extra_{i}")), ValueOwned::from(i)));
    }
    fields.push((KeyOwned::new("code.line.number"), ValueOwned::from(31i64)));
    let record = record.to_builder().key_values(&fields[..]).build();
    appender().append(&record, &diags).unwrap();

    let logs = exporter.get_emitted_logs().unwrap();
    let mut expected = vec![column(21)];
    expected.extend((0..20).map(|i| (format!("extra_{i}"), AnyValue::Int(i))));
    expected.push(line(31));
    assert_eq!(attrs_vec(&logs[0].record), expected);
}

#[test]
fn opentelemetry_appender_extracts_trace_context_and_preserves_incomplete_or_invalid_fields() {
    let exporter = InMemoryLogExporter::default();
    let provider = SdkLoggerProvider::builder()
        .with_batch_exporter(exporter.clone())
        .build();
    let appender = OpentelemetryLog::new(
        InstrumentationScope::builder("trace-scope").build(),
        provider.clone(),
    );
    let emit = |record: &Record, diags: &dyn Diagnostic| {
        appender.append(record, diags).unwrap();
        provider.force_flush().unwrap();
        let log = exporter.get_emitted_logs().unwrap().pop().unwrap();
        exporter.reset();
        log.record
    };

    let trace_hex = "fedcba9876543210fedcba9876543210";
    let span_hex = "0102030405060708";
    let kvs = [
        (kv::Key::new("trace_id"), Value::str(trace_hex)),
        (kv::Key::new("span_id"), Value::str(span_hex)),
        (kv::Key::new("sampled"), Value::bool(false)),
        (kv::Key::new("trace_sampled"), Value::bool(true)),
    ];
    let attributes = [
        ("trace_id".to_owned(), AnyValue::from(trace_hex)),
        ("span_id".to_owned(), AnyValue::from(span_hex)),
        ("sampled".to_owned(), AnyValue::Boolean(false)),
        ("trace_sampled".to_owned(), AnyValue::Boolean(true)),
    ];
    let bare = RecordBuilder::new().build();
    let fastrace = FastraceDiagnostic::new();
    let raw_trace_id = 0x0af7_6519_16cd_43dd_8448_eb21_1c80_319cu128;
    for (sampled, flags) in [
        (true, TraceFlags::SAMPLED),
        (false, TraceFlags::NOT_SAMPLED),
    ] {
        let root = Span::root(
            "root",
            SpanContext::new(FastraceTraceId(raw_trace_id), FastraceSpanId(0)).sampled(sampled),
        );
        let _guard = root.set_local_parent();
        let span_id = SpanContext::current_local_parent().unwrap().span_id;
        for range in [0..0, 0..1, 0..4, 2..3, 3..4] {
            let record = bare.to_builder().key_values(&kvs[range.clone()]).build();
            let log = emit(&record, &fastrace);
            let context = log.trace_context().unwrap();
            assert_eq!(context.trace_id, TraceId::from(raw_trace_id));
            assert_eq!(context.span_id, SpanId::from(span_id.0));
            assert_eq!(context.trace_flags, Some(flags));
            assert_eq!(attrs_vec(&log), attributes[range]);
        }
    }

    let complete = bare.to_builder().key_values(&kvs[..]).build();
    let log = emit(&complete, &fastrace);
    assert!(log.trace_context().is_none());
    assert_eq!(attrs_vec(&log), attributes);

    let ids = StaticDiagnostic::new([("trace_id", trace_hex), ("span_id", span_hex)]);
    let sampling = StaticDiagnostic::new([("sampled", false)]);
    let diags = [&ids as &dyn Diagnostic, &sampling];
    for (diag, flags) in [
        (&ids as &dyn Diagnostic, None),
        (&diags, Some(TraceFlags::NOT_SAMPLED)),
    ] {
        let log = emit(&bare, diag);
        let context = log.trace_context().unwrap();
        assert_eq!(context.trace_id, TraceId::from_hex(trace_hex).unwrap());
        assert_eq!(context.span_id, SpanId::from_hex(span_hex).unwrap());
        assert_eq!(context.trace_flags, flags);
        assert!(attrs_vec(&log).is_empty());
    }

    let unknown = StaticDiagnostic::new([("sampled", "unknown")]);
    let ordinary = StaticDiagnostic::new([("trace_sampled", true)]);
    let shadowed = [&ids as &dyn Diagnostic, &sampling, &unknown, &ordinary];
    let log = emit(&bare, &shadowed);
    assert_eq!(log.trace_context().unwrap().trace_flags, None);
    assert_eq!(
        attrs_vec(&log),
        [
            ("sampled".to_owned(), AnyValue::from("unknown")),
            ("trace_sampled".to_owned(), AnyValue::Boolean(true)),
        ]
    );

    let thread_local = ThreadLocalDiagnostic::new();
    {
        let _guard = ThreadLocalDiagnostic::scope([("span_id", span_hex)]);
        let log = emit(&bare, &thread_local);
        assert!(log.trace_context().is_none());
        assert_eq!(attrs_vec(&log), attributes[1..2]);
    }
    let _guard = ThreadLocalDiagnostic::scope([("trace_id", "invalid")]);
    let diags = [&ids as &dyn Diagnostic, &thread_local];
    let log = emit(&bare, &diags);
    assert!(log.trace_context().is_none());
    assert_eq!(
        attrs_vec(&log),
        [
            attributes[1].clone(),
            ("trace_id".to_owned(), AnyValue::from("invalid")),
        ]
    );
}

#[test]
fn opentelemetry_appender_supports_make_body_layout_and_surfaces_body_errors() {
    #[derive(Debug)]
    struct FailingBody;

    impl MakeBody for FailingBody {
        fn create(&self, _record: &Record, _diags: &dyn Diagnostic) -> Result<AnyValue, Error> {
            Err(Error::new("body encoding failure"))
        }
    }

    let exporter = InMemoryLogExporter::default();
    let provider = SdkLoggerProvider::builder()
        .with_batch_exporter(exporter.clone())
        .build();
    let appender = OpentelemetryLog::new(
        InstrumentationScope::builder("json-body").build(),
        provider.clone(),
    )
    .with_make_body(MakeBodyLayout::new(JsonLayout::new().utc()));
    let logger = LoggerBuilder::new().append(appender).build();

    logforth::info!(logger, ["port" = 8080u64], "json body line");
    provider.force_flush().unwrap();

    let logs = exporter.get_emitted_logs().unwrap();
    assert_eq!(logs.len(), 1);
    let Some(AnyValue::Bytes(bytes)) = logs[0].record.body() else {
        panic!("expected AnyValue::Bytes from MakeBodyLayout");
    };
    let text = std::str::from_utf8(bytes).unwrap();
    assert!(text.starts_with('{') && text.ends_with('}'));
    assert!(text.contains("\"message\":\"json body line\""));
    assert!(text.contains("\"port\":8080"));

    let fail_exporter = InMemoryLogExporter::default();
    let provider = SdkLoggerProvider::builder()
        .with_batch_exporter(fail_exporter.clone())
        .build();
    let fail_appender = OpentelemetryLog::new(
        InstrumentationScope::builder("fail-body").build(),
        provider.clone(),
    )
    .with_make_body(FailingBody);
    let err = fail_appender
        .append(&RecordBuilder::new().build(), &())
        .unwrap_err();
    assert_eq!(err.message(), "body encoding failure");
    provider.force_flush().unwrap();
    assert!(fail_exporter.get_emitted_logs().unwrap().is_empty());
}
