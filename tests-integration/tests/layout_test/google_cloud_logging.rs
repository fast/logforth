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

use std::time::Duration;
use std::time::SystemTime;

use logforth::Diagnostic;
use logforth::Error;
use logforth::Layout;
use logforth::LoggerBuilder;
use logforth::diagnostic::StaticDiagnostic;
use logforth::kv::Key;
use logforth::kv::Value;
use logforth::kv::Visitor;
use logforth::layout::GoogleCloudLoggingLayout;
use logforth::record::Level;
use logforth::record::Record;
use logforth::record::RecordBuilder;
use tests_integration::RecordingAppender;
use tests_integration::RecordingErrorSink;

const DEFAULT_GCL_LAYOUT: GoogleCloudLoggingLayout = GoogleCloudLoggingLayout::new();

fn render<L: Layout>(layout: &L, record: &Record<'_>, diags: &dyn Diagnostic) -> String {
    let mut buf = Vec::new();
    layout.format(record, diags, &mut buf).unwrap();
    String::from_utf8(buf).unwrap()
}

#[test]
fn logger_name_routes_to_payload_or_labels_with_structured_fields_taking_precedence() {
    let named = RecordBuilder::new()
        .logger_name_static("db")
        .module_path_static("app::storage")
        .build();
    let diags = StaticDiagnostic::new([("logger", "diagnostic")]);
    let fields = [(Key::new("logger"), Value::static_str("explicit"))];
    let explicit = named.to_builder().key_values(fields.as_slice()).build();
    for (record, context, expected) in [
        (&named, &() as &dyn Diagnostic, "db"),
        (&named, &diags, "diagnostic"),
        (&explicit, &diags, "explicit"),
    ] {
        let payload = render(&DEFAULT_GCL_LAYOUT, record, context);
        assert!(payload.starts_with(&format!(r#"{{"logger":"{expected}","#)));
        assert_eq!(payload.matches(r#""logger":"#).count(), 1);
        assert!(payload.contains(r#""function":"app::storage""#));

        let layout = GoogleCloudLoggingLayout::new().label_keys(["logger"]);
        let labeled = render(&layout, record, context);
        assert!(labeled.contains(&format!(
            r#""logging.googleapis.com/labels":{{"logger":"{expected}"}}"#
        )));
        assert_eq!(labeled.matches(r#""logger":"#).count(), 1);
    }
}

#[test]
fn gcl_layout_maps_all_levels_omits_empty_source_location_and_preserves_prefix() {
    let ts = SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_700);

    let expected_severities = [
        (Level::Trace, "DEBUG"),
        (Level::Trace2, "DEBUG"),
        (Level::Trace3, "DEBUG"),
        (Level::Trace4, "DEBUG"),
        (Level::Debug, "DEBUG"),
        (Level::Debug2, "DEBUG"),
        (Level::Debug3, "DEBUG"),
        (Level::Debug4, "DEBUG"),
        (Level::Info, "INFO"),
        (Level::Info2, "INFO"),
        (Level::Info3, "NOTICE"),
        (Level::Info4, "NOTICE"),
        (Level::Warn, "WARNING"),
        (Level::Warn2, "WARNING"),
        (Level::Warn3, "WARNING"),
        (Level::Warn4, "WARNING"),
        (Level::Error, "ERROR"),
        (Level::Error2, "ERROR"),
        (Level::Error3, "ERROR"),
        (Level::Error4, "ERROR"),
        (Level::Fatal, "CRITICAL"),
        (Level::Fatal2, "CRITICAL"),
        (Level::Fatal3, "ALERT"),
        (Level::Fatal4, "EMERGENCY"),
    ];
    assert_eq!(expected_severities.map(|(l, _)| l), Level::ALL);

    for (level, expected_severity) in expected_severities {
        let record = RecordBuilder::new()
            .time(ts)
            .level(level)
            .payload(format_args!("event"))
            .build();
        assert_eq!(
            render(&DEFAULT_GCL_LAYOUT, &record, &()),
            format!(
                r#"{{"severity":"{expected_severity}","timestamp":"2023-11-14T22:13:20.1234567Z","message":"event"}}"#
            ),
        );
    }

    let partial_location = RecordBuilder::new()
        .time(ts)
        .level(Level::Info)
        .file_static("src/lib.rs")
        .payload(format_args!("partial"))
        .build();
    let mut prefixed = b"head|".to_vec();
    DEFAULT_GCL_LAYOUT
        .format(&partial_location, &(), &mut prefixed)
        .unwrap();
    assert_eq!(
        std::str::from_utf8(&prefixed).unwrap(),
        r#"head|{"severity":"INFO","timestamp":"2023-11-14T22:13:20.1234567Z","message":"partial","logging.googleapis.com/sourceLocation":{"file":"src/lib.rs"}}"#,
    );
}

#[test]
fn gcl_layout_routes_trace_fields_stringifies_labels_overrides_diags_and_preserves_128bit_numbers()
{
    let ts = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let base_diags = StaticDiagnostic::new([
        ("trace_id", "0123456789abcdef0123456789abcdef"),
        ("span_id", "0011223344556677"),
        ("sampled", "non-bool-from-diag"),
        ("region", "us-central1"),
        ("label_override", "from-diag"),
        ("shared", "from-diag"),
    ]);
    let flag_diags = StaticDiagnostic::new([("sampled", false), ("trace_sampled", true)]);
    let composed_diags: [&dyn Diagnostic; 2] = [&base_diags, &flag_diags];

    let dynamic_label = String::from("canary");
    let nested_list = [Value::u128(u128::MAX), Value::f64(f64::NAN)];
    let nested_map = [(Key::new("min"), Value::i128(i128::MIN))];
    let kvs = [
        (Key::new("sampled"), Value::bool(true)),
        (Key::new("label_override"), Value::static_str("from-record")),
        (Key::new("port"), Value::u64(8080)),
        (Key::new("canary"), Value::bool(true)),
        (Key::new("tier"), Value::str(&dynamic_label)),
        (Key::new("shared"), Value::static_str("from-record")),
        (Key::new("big_u"), Value::u128(u128::MAX)),
        (Key::new("list"), Value::list(&nested_list)),
        (Key::new("map"), Value::map(&nested_map)),
    ];
    let record = RecordBuilder::new()
        .time(ts)
        .level(Level::Warn)
        .module_path_static("app::worker")
        .file_static("src/worker.rs")
        .line(Some(88))
        .key_values(kvs.as_slice())
        .payload(format_args!("job delayed"))
        .build();

    let with_trace = GoogleCloudLoggingLayout::new()
        .trace_project_id("demo-proj")
        .label_keys(["region", "label_override", "port", "canary", "tier"]);
    assert_eq!(
        render(&with_trace, &record, &composed_diags),
        concat!(
            r#"{"big_u":340282366920938463463374607431768211455,"#,
            r#""list":[340282366920938463463374607431768211455,null],"#,
            r#""map":{"min":-170141183460469231731687303715884105728},"#,
            r#""sampled":true,"shared":"from-record","trace_sampled":true,"#,
            r#""severity":"WARNING","timestamp":"2023-11-14T22:13:20Z","message":"job delayed","#,
            r#""logging.googleapis.com/labels":{"canary":"true","label_override":"from-record","port":"8080","region":"us-central1","tier":"canary"},"#,
            r#""logging.googleapis.com/trace":"projects/demo-proj/traces/0123456789abcdef0123456789abcdef","#,
            r#""logging.googleapis.com/spanId":"0011223344556677","#,
            r#""logging.googleapis.com/trace_sampled":false,"#,
            r#""logging.googleapis.com/sourceLocation":{"file":"src/worker.rs","line":88,"function":"app::worker"}}"#,
        ),
    );

    // Without `trace_project_id`, `trace_id`, `span_id`, and `sampled` remain ordinary payload
    // keys.
    let without_trace = GoogleCloudLoggingLayout::default();
    let plain_kvs = [
        (Key::new("trace_id"), Value::static_str("abc")),
        (Key::new("sampled"), Value::bool(true)),
    ];
    let plain_record = RecordBuilder::new()
        .time(ts)
        .level(Level::Info)
        .key_values(plain_kvs.as_slice())
        .payload(format_args!("ok"))
        .build();
    assert_eq!(
        render(&without_trace, &plain_record, &()),
        r#"{"sampled":true,"trace_id":"abc","severity":"INFO","timestamp":"2023-11-14T22:13:20Z","message":"ok"}"#,
    );
}

#[test]
fn gcl_layout_extracts_trace_context_only_from_diagnostics() {
    let layout = GoogleCloudLoggingLayout::new().trace_project_id("demo");
    let ids = StaticDiagnostic::new([
        ("trace_id", "0123456789abcdef0123456789abcdef"),
        ("span_id", "0011223344556677"),
    ]);
    let sampled = StaticDiagnostic::new([("sampled", true)]);
    let diags: [&dyn Diagnostic; 2] = [&ids, &sampled];
    let kvs = [
        (
            Key::new("trace_id"),
            Value::static_str("fedcba9876543210fedcba9876543210"),
        ),
        (Key::new("span_id"), Value::static_str("7766554433221100")),
        (Key::new("sampled"), Value::bool(false)),
    ];
    let complete = RecordBuilder::new()
        .time(SystemTime::UNIX_EPOCH)
        .level(Level::Info)
        .payload(format_args!("event"))
        .key_values(&kvs[..])
        .build();
    let standalone = complete.to_builder().key_values(&kvs[..1]).build();
    let envelope = r#""severity":"INFO","timestamp":"1970-01-01T00:00:00Z","message":"event""#;
    let record_id = r#""trace_id":"fedcba9876543210fedcba9876543210""#;
    let diagnostic_context = concat!(
        r#""logging.googleapis.com/trace":"projects/demo/traces/0123456789abcdef0123456789abcdef","#,
        r#""logging.googleapis.com/spanId":"0011223344556677","logging.googleapis.com/trace_sampled":true"#,
    );
    assert_eq!(
        render(&layout, &standalone, &()),
        format!("{{{record_id},{envelope}}}")
    );
    assert_eq!(
        render(&layout, &standalone, &diags),
        format!("{{{record_id},{envelope},{diagnostic_context}}}")
    );
    let labeled = layout.clone().label_keys(["trace_id", "sampled"]);
    assert_eq!(
        render(&labeled, &standalone, &diags),
        format!(
            r#"{{{envelope},"logging.googleapis.com/labels":{{{record_id}}},{diagnostic_context}}}"#
        )
    );
    let record_span = r#""span_id":"7766554433221100""#;
    assert_eq!(
        render(&layout, &complete, &()),
        format!(r#"{{"sampled":false,{record_span},{record_id},{envelope}}}"#)
    );
    assert_eq!(
        render(&labeled, &complete, &diags),
        format!(
            r#"{{{record_span},{envelope},"logging.googleapis.com/labels":{{"sampled":"false",{record_id}}},{diagnostic_context}}}"#
        )
    );
}

#[test]
fn gcl_layout_routes_diagnostic_fields_after_invalid_id_overrides() {
    let layout = GoogleCloudLoggingLayout::new().trace_project_id("demo");
    let record = RecordBuilder::new()
        .time(SystemTime::UNIX_EPOCH)
        .level(Level::Info)
        .payload(format_args!("event"))
        .build();
    let ids = StaticDiagnostic::new([
        ("trace_id", "0123456789abcdef0123456789abcdef"),
        ("span_id", "0011223344556677"),
    ]);
    let sampled = StaticDiagnostic::new([("sampled", false)]);
    let invalid_span = StaticDiagnostic::new([("span_id", "invalid")]);
    let unknown = StaticDiagnostic::new([("sampled", "unknown")]);
    let invalid_trace = StaticDiagnostic::new([("trace_id", "invalid")]);
    let diags: [&dyn Diagnostic; 5] = [&ids, &sampled, &invalid_span, &unknown, &invalid_trace];
    let envelope = r#""severity":"INFO","timestamp":"1970-01-01T00:00:00Z","message":"event""#;
    let trace =
        r#""logging.googleapis.com/trace":"projects/demo/traces/0123456789abcdef0123456789abcdef""#;
    assert_eq!(
        render(&layout, &record, &&diags[..3]),
        format!(
            r#"{{"span_id":"invalid",{envelope},{trace},"logging.googleapis.com/trace_sampled":false}}"#
        )
    );
    assert_eq!(
        render(&layout, &record, &&diags[..4]),
        format!(r#"{{"sampled":"unknown","span_id":"invalid",{envelope},{trace}}}"#)
    );
    assert_eq!(
        render(&layout, &record, &diags),
        format!(r#"{{"sampled":"unknown","span_id":"invalid","trace_id":"invalid",{envelope}}}"#)
    );
}

#[derive(Debug)]
struct FailingDiag;

impl Diagnostic for FailingDiag {
    fn visit(&self, _: &mut dyn Visitor) -> Result<(), Error> {
        Err(Error::new("gcl diagnostic failure"))
    }
}

#[test]
fn gcl_layout_handles_timestamp_and_diagnostic_errors_without_corrupting_buffer() {
    let layout = GoogleCloudLoggingLayout::new();
    let out_of_range = SystemTime::UNIX_EPOCH + Duration::from_secs(300_000_000_000);
    let bad_ts_record = RecordBuilder::new()
        .time(out_of_range)
        .payload(format_args!("overflow"))
        .build();

    let mut buf = b"untouched".to_vec();
    let ts_err = layout.format(&bad_ts_record, &(), &mut buf).unwrap_err();
    assert_eq!(ts_err.message(), "invalid record timestamp");
    assert_eq!(buf, b"untouched");

    let valid_record = RecordBuilder::new()
        .time(SystemTime::UNIX_EPOCH)
        .payload(format_args!("ok"))
        .build();
    let diag_err = layout
        .format(&valid_record, &FailingDiag, &mut buf)
        .unwrap_err();
    assert_eq!(diag_err.message(), "gcl diagnostic failure");
    assert_eq!(buf, b"untouched");

    let errors = RecordingErrorSink::default();
    let sink = RecordingAppender::with_layout(layout);
    let logger = LoggerBuilder::new()
        .error_sink(errors.clone())
        .dispatch(|d| d.diagnostic(FailingDiag).append(sink.clone()))
        .build();

    logger.log(&bad_ts_record);
    logger.log(&valid_record);
    logger.flush();

    assert!(sink.lines().is_empty());
    let recorded = errors.errors();
    assert_eq!(recorded.len(), 2);
    assert!(recorded[0].starts_with("failed to append record: invalid record timestamp"));
    assert!(recorded[1].starts_with("failed to append record: gcl diagnostic failure"));
}
