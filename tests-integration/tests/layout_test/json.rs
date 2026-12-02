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
use logforth::layout::JsonLayout;
use logforth::layout::json::jiff::tz;
use logforth::layout::json::jiff::tz::TimeZone;
use logforth::record::Level;
use logforth::record::Record;
use logforth::record::RecordBuilder;
use tests_integration::RecordingAppender;
use tests_integration::RecordingErrorSink;

fn render<L: Layout>(layout: &L, record: &Record<'_>, diags: &dyn Diagnostic) -> String {
    let mut buf = Vec::new();
    layout.format(record, diags, &mut buf).unwrap();
    String::from_utf8(buf).unwrap()
}

#[test]
fn json_layout_formats_timestamps_precisions_and_location_omission() {
    let ts = SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_700);
    let record = RecordBuilder::new()
        .time(ts)
        .level(Level::Info)
        .module_path_static("app::http")
        .file_static("src/server/http.rs")
        .line(Some(42))
        .column(None)
        .payload(format_args!("ready"))
        .build();

    let offset_utc = JsonLayout::new().timezone(TimeZone::UTC);
    assert_eq!(
        render(&offset_utc, &record, &()),
        r#"{"timestamp":"2023-11-14T22:13:20.123456+00:00","level":"INFO","module_path":"app::http","file":"src/server/http.rs","line":42,"message":"ready"}"#,
    );

    let zulu = offset_utc.clone().utc();
    let with_column = record.to_builder().column(Some(7)).build();
    assert_eq!(
        render(&zulu, &with_column, &()),
        r#"{"timestamp":"2023-11-14T22:13:20.123456Z","level":"INFO","module_path":"app::http","file":"src/server/http.rs","line":42,"column":7,"message":"ready"}"#,
    );

    let minus_five = zulu
        .clone()
        .timezone(tz::offset(-5).to_time_zone())
        .precision(9);
    let mut prefixed = b"head|".to_vec();
    minus_five.format(&record, &(), &mut prefixed).unwrap();
    assert_eq!(
        std::str::from_utf8(&prefixed).unwrap(),
        r#"head|{"timestamp":"2023-11-14T17:13:20.123456700-05:00","level":"INFO","module_path":"app::http","file":"src/server/http.rs","line":42,"message":"ready"}"#,
    );

    let precision_cases = [
        (0, "2023-11-14T22:13:20Z"),
        (1, "2023-11-14T22:13:20.1Z"),
        (3, "2023-11-14T22:13:20.123Z"),
        (6, "2023-11-14T22:13:20.123456Z"),
        (9, "2023-11-14T22:13:20.123456700Z"),
        (12, "2023-11-14T22:13:20.123456700Z"),
    ];
    for (precision, expected_ts) in precision_cases {
        let layout = JsonLayout::default().utc().precision(precision);
        assert_eq!(
            render(&layout, &record, &()),
            format!(
                r#"{{"timestamp":"{expected_ts}","level":"INFO","module_path":"app::http","file":"src/server/http.rs","line":42,"message":"ready"}}"#
            ),
        );
    }

    let unset_location = RecordBuilder::new()
        .time(ts)
        .level(Level::Info)
        .payload(format_args!("ready"))
        .build();
    assert_eq!(
        render(&zulu, &unset_location, &()),
        r#"{"timestamp":"2023-11-14T22:13:20.123456Z","level":"INFO","message":"ready"}"#,
    );

    let without_file = record.to_builder().file(None).build();
    assert_eq!(
        render(&zulu, &without_file, &()),
        r#"{"timestamp":"2023-11-14T22:13:20.123456Z","level":"INFO","module_path":"app::http","line":42,"message":"ready"}"#,
    );

    let file_without_line = with_column
        .to_builder()
        .module_path(None)
        .line(None)
        .build();
    assert_eq!(
        render(&zulu, &file_without_line, &()),
        r#"{"timestamp":"2023-11-14T22:13:20.123456Z","level":"INFO","file":"src/server/http.rs","column":7,"message":"ready"}"#,
    );
}

#[test]
fn json_layout_streams_attributes_in_insertion_order_with_structured_values() {
    let ts = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let layout = JsonLayout::new().utc().precision(0);
    let diags = StaticDiagnostic::new([("env", "prod"), ("region", "us-east-1")]);

    let nested_list = [Value::i64(1), Value::f64(f64::NAN), Value::str("ok")];
    let nested_map = [(Key::new("k"), Value::u64(3))];
    let kvs = [
        (Key::new("zeta"), Value::u64(1)),
        (Key::new("alpha"), Value::bool(false)),
        (Key::new("none"), Value::none()),
        (Key::new("inf"), Value::f64(f64::INFINITY)),
        (Key::new("big_u"), Value::u128(u128::MAX)),
        (Key::new("big_i"), Value::i128(i128::MIN)),
        (Key::new("bytes"), Value::bytes(b"hi")),
        (Key::new("list"), Value::list(&nested_list)),
        (Key::new("map"), Value::map(&nested_map)),
        (Key::new("bounds"), Value::serde(&(i128::MIN, u128::MAX))),
    ];

    let req_id = 42u64;
    let out = render(
        &layout,
        &RecordBuilder::new()
            .time(ts)
            .level(Level::Warn2)
            .module_path_static("app::worker")
            .file_static("src/worker.rs")
            .line(Some(99))
            .key_values(kvs.as_slice())
            .payload(format_args!("handled \"req\" {req_id}\nnext"))
            .build(),
        &diags,
    );
    assert_eq!(
        out,
        concat!(
            r#"{"timestamp":"2023-11-14T22:13:20Z","level":"WARN2","module_path":"app::worker","file":"src/worker.rs","line":99,"message":"handled \"req\" 42\nnext","#,
            r#""attributes":{"zeta":1,"alpha":false,"none":null,"inf":null,"#,
            r#""big_u":340282366920938463463374607431768211455,"big_i":-170141183460469231731687303715884105728,"#,
            r#""bytes":[104,105],"list":[1,null,"ok"],"map":{"k":3},"#,
            r#""bounds":[-170141183460469231731687303715884105728,340282366920938463463374607431768211455]},"#,
            r#""context":{"env":"prod","region":"us-east-1"}}"#,
        ),
    );
}

#[derive(Debug)]
struct FailingDiag;

impl Diagnostic for FailingDiag {
    fn visit(&self, _: &mut dyn Visitor) -> Result<(), Error> {
        Err(Error::new("diagnostic failure"))
    }
}

#[derive(Debug)]
struct PartialFailingDiag;

impl Diagnostic for PartialFailingDiag {
    fn visit(&self, visitor: &mut dyn Visitor) -> Result<(), Error> {
        visitor.visit(Key::new("k").view(), Value::u64(1).view())?;
        Err(Error::new("partial diagnostic failure"))
    }
}

#[test]
fn json_layout_rolls_back_buffer_on_errors_without_panicking_and_routes_to_error_sink() {
    let layout = JsonLayout::new().utc();
    let ts = SystemTime::UNIX_EPOCH;

    let out_of_range = SystemTime::UNIX_EPOCH + Duration::from_secs(300_000_000_000);
    let bad_ts_record = RecordBuilder::new()
        .time(out_of_range)
        .payload(format_args!("overflow"))
        .build();
    let mut buf = b"untouched".to_vec();
    assert!(layout.format(&bad_ts_record, &(), &mut buf).is_err());
    assert_eq!(buf, b"untouched");

    let valid_record = RecordBuilder::new()
        .time(ts)
        .payload(format_args!("ok"))
        .build();
    struct FallibleSerialize;

    impl serde::Serialize for FallibleSerialize {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("invalid field"))
        }
    }

    let fields = [(Key::new("bad"), Value::serde(&FallibleSerialize))];
    let bad_field = valid_record
        .to_builder()
        .key_values(fields.as_slice())
        .build();
    assert!(layout.format(&bad_field, &(), &mut buf).is_err());
    assert_eq!(buf, b"untouched");

    let diag_err = layout
        .format(&valid_record, &FailingDiag, &mut buf)
        .unwrap_err();
    assert_eq!(diag_err.message(), "diagnostic failure");
    assert_eq!(buf, b"untouched");

    let mid_err = layout
        .format(&valid_record, &PartialFailingDiag, &mut buf)
        .unwrap_err();
    assert_eq!(mid_err.message(), "partial diagnostic failure");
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
    assert_eq!(errors.errors().len(), 2);
}
