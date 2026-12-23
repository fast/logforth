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

use std::cell::Cell;
use std::time::Duration;
use std::time::SystemTime;

use logforth::context::Context;
use logforth::context::ContextFields;
use logforth::kv;
use logforth::kv::Key;
use logforth::kv::LogValue;
use logforth::kv::Value;
use logforth::layout::Layout;
use logforth::layout::google_cloud_logging::GoogleCloudLoggingLayout;
use logforth::record::Level;
use logforth::record::Message;
use logforth::record::RecordBuilder;
use serde_json::json;
use tests_integration::FailingContext;
use tests_integration::format_record;

#[test]
fn gcl_layout_maps_severity_bands_omits_empty_source_location_and_preserves_prefix() {
    let layout = GoogleCloudLoggingLayout::new();
    let ts = SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_700);

    for (level, expected_severity) in [
        (Level::Trace, "DEBUG"),
        (Level::Debug4, "DEBUG"),
        (Level::Info2, "INFO"),
        (Level::Info3, "NOTICE"),
        (Level::Warn2, "WARNING"),
        (Level::Error2, "ERROR"),
        (Level::Fatal2, "CRITICAL"),
        (Level::Fatal3, "ALERT"),
        (Level::Fatal4, "EMERGENCY"),
    ] {
        let record = RecordBuilder::new(ts)
            .level(level)
            .message(Message::new("event"))
            .build();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&format_record(&layout, &record, &()))
                .unwrap(),
            json!({"severity": expected_severity, "timestamp": "2023-11-14T22:13:20.1234567Z", "message": "event"}),
        );
    }

    let bare = RecordBuilder::new(ts).build();
    let empty = bare.to_builder().message(Message::new("")).build();
    for (record, expected) in [(bare, None), (empty, Some(json!("")))] {
        let value: serde_json::Value =
            serde_json::from_str(&format_record(&layout, &record, &())).unwrap();
        assert_eq!(value.get("message"), expected.as_ref());
    }

    let partial_location = RecordBuilder::new(ts)
        .level(Level::Info)
        .file_static("src/lib.rs")
        .message(Message::new("partial"))
        .build();
    let mut prefixed = b"head|".to_vec();
    layout
        .format(&partial_location, &(), &mut prefixed)
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(prefixed.strip_prefix(b"head|").unwrap())
            .unwrap(),
        json!({
            "severity": "INFO", "timestamp": "2023-11-14T22:13:20.1234567Z", "message": "partial",
            "logging.googleapis.com/sourceLocation": {"file": "src/lib.rs"}
        }),
    );
}

#[test]
fn gcl_layout_routes_traces_stringifies_labels_overrides_context_and_preserves_128bit_numbers() {
    let ts = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let base_ctx = ContextFields::new([
        ("trace_id", "0123456789abcdef0123456789abcdef"),
        ("span_id", "0011223344556677"),
        ("trace_flags", "00"),
        ("region", "us-central1"),
        ("label_override", "from-context"),
        ("shared", "from-context"),
    ]);
    let flag_ctx = ContextFields::new([("sampled", false), ("trace_sampled", true)]);
    let composed_ctx: [&dyn Context; 2] = [&base_ctx, &flag_ctx];

    let dynamic_label = String::from("canary");
    let nested_list = [
        Value::i128(i128::MIN),
        Value::u128(u128::MAX),
        Value::f64(f64::NAN),
    ];
    let nested_map = [(Key::new("min"), Value::i64(-42))];
    let kvs = [
        (Key::new("event_name"), Value::static_str("business")),
        (
            Key::new("logforth.event.name"),
            Value::static_str("shadowed"),
        ),
        (Key::new("trace_flags"), Value::static_str("01")),
        (Key::new("label_override"), Value::static_str("from-record")),
        (Key::new("port"), Value::u64(8080)),
        (Key::new("canary"), Value::bool(true)),
        (Key::new("tier"), Value::str(&dynamic_label)),
        (Key::new("shared"), Value::static_str("from-record")),
        (Key::new("list"), Value::list(&nested_list)),
        (Key::new("map"), Value::map(&nested_map)),
    ];
    let record = RecordBuilder::new(ts)
        .level(Level::Warn)
        .event_name_static("job.delayed")
        .module_path_static("app::worker")
        .file_static("src/worker.rs")
        .line(Some(88))
        .attributes(kvs.as_slice())
        .message(Message::new("job delayed"))
        .build();

    let with_trace = GoogleCloudLoggingLayout::new()
        .trace_project_id("demo-proj")
        .label_keys(["region", "label_override", "port", "canary", "tier"]);
    let raw = format_record(&with_trace, &record, &composed_ctx);
    let bounds = format!("[{},{},null]", i128::MIN, u128::MAX);
    assert!(raw.contains(&bounds), "{raw}");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&raw).unwrap(),
        json!({
            "list": serde_json::from_str::<serde_json::Value>(&bounds).unwrap(), "map": {"min": -42},
            "trace_flags": "01", "sampled": false, "shared": "from-record", "trace_sampled": true,
            "severity": "WARNING", "timestamp": "2023-11-14T22:13:20Z", "message": "job delayed",
            "logforth.event.name": "job.delayed", "event_name": "business",
            "logging.googleapis.com/labels": {"canary": "true", "label_override": "from-record", "port": "8080", "region": "us-central1", "tier": "canary"},
            "logging.googleapis.com/trace": "projects/demo-proj/traces/0123456789abcdef0123456789abcdef",
            "logging.googleapis.com/spanId": "0011223344556677",
            "logging.googleapis.com/trace_sampled": false,
            "logging.googleapis.com/sourceLocation": {"file": "src/worker.rs", "line": 88, "function": "app::worker"}
        })
    );
}

#[test]
fn gcl_layout_gives_emitted_metadata_precedence_over_matching_payload_keys() {
    let trace = "projects/demo/traces/fedcba9876543210fedcba9876543210";
    let ctx = ContextFields::new([
        ("message", "fallback"),
        ("logging.googleapis.com/trace", trace),
        ("logging.googleapis.com/insertId", "request-1"),
        ("trace_id", "0123456789abcdef0123456789abcdef"),
        ("zone", "us-west1-a"),
    ]);
    let fields = [
        (Key::new("timestamp"), Value::u64(1)),
        (Key::new("logging.googleapis.com/labels"), Value::none()),
        (Key::new("severity"), Value::static_str("business")),
        (Key::new("zone"), Value::static_str("us-east1-b")),
    ];
    let record = RecordBuilder::new(SystemTime::UNIX_EPOCH)
        .attributes(&fields)
        .build();
    let layout = GoogleCloudLoggingLayout::new().label_keys(["severity", "zone"]);
    let raw = format_record(&layout, &record, &ctx);
    let payload: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(payload["message"], "fallback");
    assert_eq!(payload["logging.googleapis.com/trace"], trace);

    let layout = layout.trace_project_id("demo");
    let record = record.to_builder().message(Message::new("ready")).build();
    assert_eq!(
        format_record(&layout, &record, &ctx),
        concat!(
            r#"{"logging.googleapis.com/insertId":"request-1","#,
            r#""severity":"INFO","timestamp":"1970-01-01T00:00:00Z","message":"ready","#,
            r#""logging.googleapis.com/labels":{"severity":"business","zone":"us-east1-b"},"#,
            r#""logging.googleapis.com/trace":"projects/demo/traces/0123456789abcdef0123456789abcdef"}"#,
        ),
    );
}

#[test]
fn gcl_layout_keeps_the_last_occurrence_without_reading_shadowed_attributes() {
    let evaluated = Cell::new(false);
    let shadowed = kv::lazy(|| {
        evaluated.set(true);
        0_u64
    });
    let nested = [
        (Key::new("id"), Value::u64(1)),
        (Key::new("severity"), Value::u64(2)),
        (Key::borrowed("id"), Value::none()),
    ];
    let items = [Value::map(&nested), Value::map(&nested)];
    let ctx = ContextFields::new([("items", Value::list(&items).to_owned())]);
    let mut data = vec![(Key::new("id"), shadowed.log_value()); 20];
    data.extend(nested);
    let fields = [
        (Key::new("data"), shadowed.log_value()),
        (Key::new("severity"), Value::static_str("payload")),
        (Key::new("data"), Value::map(&data)),
    ];
    let record = RecordBuilder::new(SystemTime::UNIX_EPOCH)
        .attributes(&fields)
        .build();
    assert_eq!(
        format_record(&GoogleCloudLoggingLayout::new(), &record, &ctx),
        concat!(
            r#"{"data":{"severity":2,"id":null},"#,
            r#""items":[{"severity":2,"id":null},{"severity":2,"id":null}],"#,
            r#""severity":"INFO","timestamp":"1970-01-01T00:00:00Z"}"#,
        ),
    );
    assert!(!evaluated.get());
}

#[test]
fn gcl_layout_extracts_trace_fields_only_from_context() {
    let layout = GoogleCloudLoggingLayout::new().trace_project_id("demo");
    let ids = ContextFields::new([
        ("trace_id", "0123456789abcdef0123456789abcdef"),
        ("span_id", "0011223344556677"),
    ]);
    let flags = ContextFields::new([("trace_flags", "03")]);
    let ctx: [&dyn Context; 2] = [&ids, &flags];
    let kvs = [
        (
            Key::new("trace_id"),
            Value::static_str("fedcba9876543210fedcba9876543210"),
        ),
        (Key::new("trace_flags"), Value::static_str("00")),
    ];
    let record = RecordBuilder::new(SystemTime::UNIX_EPOCH)
        .level(Level::Info)
        .message(Message::new("event"))
        .attributes(&kvs[..])
        .build();
    let labeled = layout.label_keys(["trace_id", "span_id", "trace_flags"]);
    let raw = format_record(&labeled, &record, &());
    let record_only = serde_json::from_str::<serde_json::Value>(&raw).unwrap();
    assert!(record_only.get("logging.googleapis.com/trace").is_none());

    let raw = format_record(&labeled, &record, &ctx);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&raw).unwrap(),
        json!({
            "severity": "INFO", "timestamp": "1970-01-01T00:00:00Z", "message": "event",
            "logging.googleapis.com/labels": {"trace_id": "fedcba9876543210fedcba9876543210", "trace_flags": "00"},
            "logging.googleapis.com/trace": "projects/demo/traces/0123456789abcdef0123456789abcdef",
            "logging.googleapis.com/spanId": "0011223344556677",
            "logging.googleapis.com/trace_sampled": true
        })
    );
}

#[test]
fn gcl_layout_routes_context_fields_after_invalid_id_overrides() {
    let layout = GoogleCloudLoggingLayout::new().trace_project_id("demo");
    let record = RecordBuilder::new(SystemTime::UNIX_EPOCH)
        .level(Level::Info)
        .message(Message::new("event"))
        .build();
    let ids = ContextFields::new([
        ("trace_id", "0123456789abcdef0123456789abcdef"),
        ("span_id", "0011223344556677"),
    ]);
    let flags = ContextFields::new([("trace_flags", "01")]);
    let invalid_span = ContextFields::new([("span_id", "invalid")]);
    let unknown = ContextFields::new([("trace_flags", "unknown")]);
    let invalid_trace = ContextFields::new([("trace_id", "invalid")]);
    let ctx: [&dyn Context; 5] = [&ids, &flags, &invalid_span, &unknown, &invalid_trace];
    let trace = "projects/demo/traces/0123456789abcdef0123456789abcdef";
    for (count, mut expected) in [
        (
            3,
            json!({"span_id": "invalid", "logging.googleapis.com/trace": trace, "logging.googleapis.com/trace_sampled": true}),
        ),
        (
            4,
            json!({"trace_flags": "unknown", "span_id": "invalid", "logging.googleapis.com/trace": trace}),
        ),
        (
            5,
            json!({"trace_flags": "unknown", "span_id": "invalid", "trace_id": "invalid"}),
        ),
    ] {
        let raw = format_record(&layout, &record, &&ctx[..count]);
        expected["severity"] = json!("INFO");
        expected["timestamp"] = json!("1970-01-01T00:00:00Z");
        expected["message"] = json!("event");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&raw).unwrap(),
            expected
        );
    }
}

#[test]
fn gcl_layout_uses_the_last_trace_id_and_preserves_unpromoted_fields() {
    let layout = GoogleCloudLoggingLayout::new()
        .trace_project_id("demo")
        .label_keys(["trace_id", "trace_flags"]);
    let record = RecordBuilder::new(SystemTime::UNIX_EPOCH)
        .level(Level::Info)
        .build();
    let fields = ContextFields::new([("span_id", "00112233445566AF"), ("trace_flags", "03")]);
    let valid = ContextFields::new([("trace_id", "0123456789abcdef0123456789abcdef")]);
    let invalid = ContextFields::new([("trace_id", "invalid")]);
    let ctx: [&dyn Context; 4] = [&fields, &valid, &invalid, &valid];

    for (count, mut expected) in [
        (
            1,
            json!({"span_id": "00112233445566AF", "logging.googleapis.com/labels": {"trace_flags": "03"}}),
        ),
        (
            3,
            json!({"span_id": "00112233445566AF", "logging.googleapis.com/labels": {"trace_id": "invalid", "trace_flags": "03"}}),
        ),
        (
            4,
            json!({
                "logging.googleapis.com/trace": "projects/demo/traces/0123456789abcdef0123456789abcdef",
                "logging.googleapis.com/spanId": "00112233445566AF",
                "logging.googleapis.com/trace_sampled": true
            }),
        ),
    ] {
        let raw = format_record(&layout, &record, &&ctx[..count]);
        expected["severity"] = json!("INFO");
        expected["timestamp"] = json!("1970-01-01T00:00:00Z");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&raw).unwrap(),
            expected
        );
    }
}

#[test]
fn gcl_layout_stringifies_context_and_record_labels() {
    let layout = GoogleCloudLoggingLayout::new().label_keys(["attempt", "missing", "pair"]);
    let ctx = ContextFields::new([("attempt", 3)]);
    let kvs = [
        (Key::new("missing"), Value::none()),
        (Key::new("pair"), Value::debug(&(1, 2))),
    ];
    let record = RecordBuilder::new(SystemTime::UNIX_EPOCH)
        .attributes(&kvs[..])
        .build();
    let raw = format_record(&layout, &record, &ctx);
    let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(
        value["logging.googleapis.com/labels"],
        json!({"attempt": "3", "missing": "<none>", "pair": "(1, 2)"})
    );
}

#[test]
fn gcl_layout_surfaces_errors() {
    let layout = GoogleCloudLoggingLayout::new();
    let out_of_range = SystemTime::UNIX_EPOCH + Duration::from_secs(300_000_000_000);
    let bad_ts_record = RecordBuilder::new(out_of_range)
        .message(Message::new("overflow"))
        .build();

    let mut buf = b"untouched".to_vec();
    assert!(layout.format(&bad_ts_record, &(), &mut buf).is_err());
    assert!(buf.starts_with(b"untouched"));
    buf.truncate(b"untouched".len());

    let valid_record = RecordBuilder::new(SystemTime::UNIX_EPOCH)
        .message(Message::new("ok"))
        .build();
    let ctx_err = layout
        .format(
            &valid_record,
            &FailingContext::new("gcl context failure"),
            &mut buf,
        )
        .unwrap_err();
    assert_eq!(ctx_err.message(), "gcl context failure");
    assert!(buf.starts_with(b"untouched"));
}
