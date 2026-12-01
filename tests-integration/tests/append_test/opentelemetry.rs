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
use logforth::Append;
use logforth::Diagnostic;
use logforth::Error;
use logforth::LoggerBuilder;
use logforth::append::opentelemetry::MakeBody;
use logforth::append::opentelemetry::MakeBodyLayout;
use logforth::append::opentelemetry::OpentelemetryLogBuilder;
use logforth::append::opentelemetry::opentelemetry::Key;
use logforth::append::opentelemetry::opentelemetry::SpanId;
use logforth::append::opentelemetry::opentelemetry::TraceFlags;
use logforth::append::opentelemetry::opentelemetry::TraceId;
use logforth::append::opentelemetry::opentelemetry::Value as OtelValue;
use logforth::append::opentelemetry::opentelemetry::logs::AnyValue;
use logforth::append::opentelemetry::opentelemetry_sdk::logs::InMemoryLogExporter;
use logforth::append::opentelemetry::opentelemetry_sdk::logs::SdkLogRecord;
use logforth::diagnostic::FastraceDiagnostic;
use logforth::diagnostic::StaticDiagnostic;
use logforth::diagnostic::ThreadLocalDiagnostic;
use logforth::kv::KeyOwned;
use logforth::kv::Value;
use logforth::kv::ValueOwned;
use logforth::layout::JsonLayout;
use logforth::record::Level;
use logforth::record::Record;
use logforth::record::RecordBuilder;
use tests_integration::RecordingErrorSink;

fn attrs_vec(record: &SdkLogRecord) -> Vec<(String, AnyValue)> {
    record
        .attributes_iter()
        .map(|(k, v)| (k.as_str().to_owned(), v.clone()))
        .collect()
}

#[test]
fn opentelemetry_appender_preserves_event_timestamp_maps_all_levels_and_shuts_down_on_drop() {
    let exporter = InMemoryLogExporter::default();
    let appender = OpentelemetryLogBuilder::new("scope-service", exporter.clone())
        .label("service.name", "checkout")
        .labels([("deployment.environment", "staging")])
        .build();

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

    appender.flush().unwrap();
    let logs = exporter.get_emitted_logs().unwrap();
    assert_eq!(logs.len(), 1 + Level::ALL.len());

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
            ("module_path".to_owned(), AnyValue::from("app::billing")),
            ("file".to_owned(), AnyValue::from("src/billing.rs")),
            ("line".to_owned(), AnyValue::Int(42)),
            ("column".to_owned(), AnyValue::Int(7)),
        ]
    );

    for (idx, level) in Level::ALL.into_iter().enumerate() {
        let emitted = &logs[1 + idx].record;
        assert_eq!(emitted.severity_number().unwrap() as u8, level as u8);
        assert_eq!(emitted.severity_text(), Some(level.name()));
        assert!(emitted.attributes_iter().next().is_none());
    }

    assert!(!exporter.is_shutdown_called());
    drop(appender);
    assert!(exporter.is_shutdown_called());
}

#[test]
fn opentelemetry_appender_encodes_typed_attributes_and_gives_record_kvs_precedence() {
    let exporter = InMemoryLogExporter::default();
    let appender = OpentelemetryLogBuilder::new("typed-scope", exporter.clone()).build();
    let diag = StaticDiagnostic::new([("env", "from-diag"), ("region", "us-east-1")]);

    let logger = LoggerBuilder::new()
        .dispatch(|d| d.diagnostic(diag).append(appender))
        .build();

    let nested_list = ValueOwned::list([ValueOwned::from(1i64), ValueOwned::from("two")]);
    let nested_map = ValueOwned::map([(KeyOwned::new("k"), ValueOwned::from(true))]);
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
        ],
        "structured event {}",
        7
    );
    logger.flush();

    let logs = exporter.get_emitted_logs().unwrap();
    assert_eq!(logs.len(), 1);
    let rec = &logs[0].record;
    assert_eq!(rec.body(), Some(&AnyValue::from("structured event 7")));

    let attrs: Vec<(String, AnyValue)> = attrs_vec(rec)
        .into_iter()
        .filter(|(k, _)| !matches!(k.as_str(), "module_path" | "file" | "line" | "column"))
        .collect();

    let mut expected_map = HashMap::new();
    expected_map.insert(Key::new("k"), AnyValue::Boolean(true));

    assert_eq!(
        attrs,
        vec![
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
            ("map".to_owned(), AnyValue::Map(Box::new(expected_map))),
            ("region".to_owned(), AnyValue::from("us-east-1")),
        ]
    );
}

#[test]
fn opentelemetry_appender_extracts_trace_context_and_preserves_incomplete_or_invalid_fields() {
    let exporter = InMemoryLogExporter::default();
    let appender = OpentelemetryLogBuilder::new("trace-scope", exporter.clone()).build();
    let logger = LoggerBuilder::new()
        .dispatch(|d| {
            d.diagnostic(FastraceDiagnostic::new())
                .diagnostic(ThreadLocalDiagnostic::new())
                .append(appender)
        })
        .build();

    let raw_trace_id = 0x0af7_6519_16cd_43dd_8448_eb21_1c80_319cu128;
    let expected_root_span_id: SpanId;
    let override_trace_hex = "fedcba9876543210fedcba9876543210";
    let override_span_hex = "0102030405060708";

    // 1. Sampled fastrace span populates `trace_context` and consumes trace keys from attributes.
    {
        let root = Span::root(
            "sampled-root",
            SpanContext::new(FastraceTraceId(raw_trace_id), FastraceSpanId(0)),
        );
        let root_hex = SpanContext::from_span(&root).unwrap().span_id.to_string();
        expected_root_span_id = SpanId::from_hex(&root_hex).unwrap();
        let _guard = root.set_local_parent();
        logforth::info!(logger, ["user" = "alice"], "in-sampled-span");
        logforth::info!(
            logger,
            [
                "trace_id" = override_trace_hex,
                "span_id" = override_span_hex
            ],
            "override-without-sampling"
        );
        for id in [override_trace_hex, "req-123"] {
            logforth::info!(logger, ["trace_id" = id], "standalone-id");
        }
    }

    // 2. A complete record context overrides an unsampled fastrace span.
    {
        let unsampled = Span::root(
            "unsampled-root",
            SpanContext::new(FastraceTraceId(raw_trace_id), FastraceSpanId(0)).sampled(false),
        );
        let _guard = unsampled.set_local_parent();
        logforth::info!(logger, "in-unsampled-span");
        logforth::info!(
            logger,
            [
                "trace_id" = override_trace_hex,
                "span_id" = override_span_hex,
                "trace_sampled" = true,
                "sampled" = "unknown"
            ],
            "overridden-span"
        );
        logforth::info!(logger, ["sampled" = true], "override-sampling");
    }

    // 3. Custom diagnostic with only `trace_id` and `span_id` sets `trace_flags: None`.
    {
        let _guard = ThreadLocalDiagnostic::scope([
            ("trace_id", "00000000000000000000000000000001"),
            ("span_id", "0000000000000002"),
        ]);
        logforth::info!(logger, "ids-without-sampled");
    }

    // 4. Incomplete, short, or malformed trace fields stay in `attributes` with original values.
    logforth::info!(
        logger,
        [
            "trace_id" = "not-valid-hex",
            "span_id" = override_span_hex,
            "sampled" = true
        ],
        "malformed-trace-id"
    );
    logforth::info!(
        logger,
        ["trace_id" = "1", "span_id" = "2"],
        "short-non-w3c-ids"
    );
    logforth::info!(
        logger,
        ["span_id" = "ABCDEF0123456789"],
        "uppercase-unpaired"
    );

    logger.flush();
    let logs = exporter.get_emitted_logs().unwrap();
    assert_eq!(logs.len(), 11);

    let tc0 = logs[0].record.trace_context().unwrap();
    assert_eq!(tc0.trace_id, TraceId::from(raw_trace_id));
    assert_eq!(tc0.span_id, expected_root_span_id);
    assert_eq!(tc0.trace_flags, Some(TraceFlags::SAMPLED));
    for (key, _) in logs[0].record.attributes_iter() {
        assert!(!matches!(
            key.as_str(),
            "trace_id" | "span_id" | "sampled" | "trace_sampled"
        ));
    }

    let explicit = &logs[1].record;
    let tc = explicit.trace_context().unwrap();
    assert_eq!(tc.trace_id, TraceId::from_hex(override_trace_hex).unwrap());
    assert_eq!(tc.span_id, SpanId::from_hex(override_span_hex).unwrap());
    assert_eq!(tc.trace_flags, None);
    assert!(explicit.attributes_iter().all(|(key, _)| !matches!(
        key.as_str(),
        "trace_id" | "span_id" | "sampled" | "trace_sampled"
    )));

    for (log, id) in logs[2..4].iter().zip([override_trace_hex, "req-123"]) {
        let tc = log.record.trace_context().unwrap();
        assert_eq!(tc.trace_id, tc0.trace_id);
        assert_eq!(tc.span_id, tc0.span_id);
        assert_eq!(tc.trace_flags, Some(TraceFlags::SAMPLED));
        assert!(attrs_vec(&log.record).contains(&("trace_id".to_owned(), AnyValue::from(id))));
    }

    let tc1 = logs[4].record.trace_context().unwrap();
    assert_eq!(tc1.trace_id, TraceId::from(raw_trace_id));
    assert_eq!(tc1.trace_flags, Some(TraceFlags::NOT_SAMPLED));

    let tc2 = logs[5].record.trace_context().unwrap();
    assert_eq!(tc2.trace_id, TraceId::from_hex(override_trace_hex).unwrap());
    assert_eq!(tc2.span_id, SpanId::from_hex(override_span_hex).unwrap());
    assert_eq!(tc2.trace_flags, Some(TraceFlags::SAMPLED));

    assert!(
        attrs_vec(&logs[5].record).contains(&("sampled".to_owned(), AnyValue::from("unknown")))
    );

    let sampling_override = &logs[6].record;
    let tc = sampling_override.trace_context().unwrap();
    assert_eq!(tc.trace_id, tc1.trace_id);
    assert_eq!(tc.span_id, tc1.span_id);
    assert_eq!(tc.trace_flags, Some(TraceFlags::SAMPLED));
    assert!(
        sampling_override
            .attributes_iter()
            .all(|(key, _)| key.as_str() != "sampled")
    );

    let tc3 = logs[7].record.trace_context().unwrap();
    assert_eq!(tc3.trace_id, TraceId::from(1u128));
    assert_eq!(tc3.span_id, SpanId::from(2u64));
    assert_eq!(tc3.trace_flags, None);

    assert!(logs[8].record.trace_context().is_none());
    let attrs4 = attrs_vec(&logs[8].record);
    assert!(attrs4.contains(&("trace_id".to_owned(), AnyValue::from("not-valid-hex"))));
    assert!(attrs4.contains(&("span_id".to_owned(), AnyValue::from(override_span_hex))));
    assert!(attrs4.contains(&("sampled".to_owned(), AnyValue::Boolean(true))));

    assert!(logs[9].record.trace_context().is_none());
    let attrs5 = attrs_vec(&logs[9].record);
    assert!(attrs5.contains(&("trace_id".to_owned(), AnyValue::from("1"))));
    assert!(attrs5.contains(&("span_id".to_owned(), AnyValue::from("2"))));

    assert!(logs[10].record.trace_context().is_none());
    let attrs6 = attrs_vec(&logs[10].record);
    assert!(attrs6.contains(&("span_id".to_owned(), AnyValue::from("ABCDEF0123456789"))));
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
    let appender = OpentelemetryLogBuilder::new("json-body", exporter.clone())
        .make_body(MakeBodyLayout::new(JsonLayout::new().utc()))
        .build();
    let logger = LoggerBuilder::new()
        .dispatch(|d| d.append(appender))
        .build();

    logforth::info!(logger, ["port" = 8080u64], "json body line");
    logger.flush();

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
    let fail_appender = OpentelemetryLogBuilder::new("fail-body", fail_exporter.clone())
        .make_body(FailingBody)
        .build();
    let error_sink = RecordingErrorSink::default();
    let fail_logger = LoggerBuilder::new()
        .error_sink(error_sink.clone())
        .dispatch(|d| d.append(fail_appender))
        .build();

    logforth::error!(fail_logger, "dropped");
    fail_logger.flush();
    assert!(fail_exporter.get_emitted_logs().unwrap().is_empty());
    assert_eq!(
        error_sink.errors(),
        vec!["failed to append record: body encoding failure"]
    );
}
