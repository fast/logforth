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

use std::fmt;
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
use logforth::layout::LogfmtLayout;
use logforth::layout::text::jiff::tz;
use logforth::layout::text::jiff::tz::TimeZone;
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
fn logfmt_layout_formats_timestamps_precisions_and_preserves_buffer_prefix() {
    let ts = SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_700);
    let record = RecordBuilder::new()
        .time(ts)
        .level(Level::Info)
        .module_path_static("app::http")
        .file_static("src/server/http.rs")
        .line(Some(42))
        .payload(format_args!("ready"))
        .build();

    let offset_utc = LogfmtLayout::new().timezone(TimeZone::UTC);
    assert_eq!(
        render(&offset_utc, &record, &()),
        "timestamp=2023-11-14T22:13:20.123456+00:00 level=INFO module=app::http position=http.rs:42 message=ready",
    );

    let zulu = offset_utc.clone().utc();
    assert_eq!(
        render(&zulu, &record, &()),
        "timestamp=2023-11-14T22:13:20.123456Z level=INFO module=app::http position=http.rs:42 message=ready",
    );

    let minus_five = zulu
        .clone()
        .timezone(tz::offset(-5).to_time_zone())
        .precision(9);
    let mut prefixed = b"head|".to_vec();
    minus_five.format(&record, &(), &mut prefixed).unwrap();
    assert_eq!(
        std::str::from_utf8(&prefixed).unwrap(),
        "head|timestamp=2023-11-14T17:13:20.123456700-05:00 level=INFO module=app::http position=http.rs:42 message=ready",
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
        let layout = LogfmtLayout::default().utc().precision(precision);
        assert_eq!(
            render(&layout, &record, &()),
            format!(
                "timestamp={expected_ts} level=INFO module=app::http position=http.rs:42 message=ready"
            ),
        );
    }
}

struct Endpoint(&'static str, u16);

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} port={}", self.0, self.1)
    }
}

#[test]
fn logfmt_layout_formats_scalars_strings_containers_and_dynamic_payloads() {
    let ts = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let layout = LogfmtLayout::new().utc().precision(0);
    let diags = StaticDiagnostic::new([("env", "prod"), ("region", "us east")]);

    let endpoint = Endpoint("0.0.0.0", 8080);
    let list = [Value::i64(1), Value::str("two")];
    let map = [(Key::new("k"), Value::u64(3))];
    let kvs = [
        (Key::new("flag"), Value::bool(true)),
        (Key::new("neg"), Value::i64(-42)),
        (Key::new("big_i"), Value::i128(-170_141_183_460_469_231_731)),
        (Key::new("big_u"), Value::u128(340_282_366_920_938_463_463)),
        (Key::new("ratio"), Value::f64(1.5)),
        (Key::new("ch"), Value::char('x')),
        (Key::new("sp_ch"), Value::char(' ')),
        (Key::new("plain"), Value::str("ok")),
        (Key::new("eq"), Value::str("a=b")),
        (Key::new("ep"), Value::display(&endpoint)),
        (Key::new("list"), Value::list(&list)),
        (Key::new("map"), Value::map(&map)),
        (Key::new("raw"), Value::bytes(b"hi")),
    ];

    let req_id = 7u64;
    let out = render(
        &layout,
        &RecordBuilder::new()
            .time(ts)
            .level(Level::Warn2)
            .module_path_static("app::worker")
            .file_static("src/my worker.rs")
            .line(Some(99))
            .key_values(kvs.as_slice())
            .payload(format_args!("handled req={req_id}"))
            .build(),
        &diags,
    );
    assert_eq!(
        out,
        concat!(
            r#"timestamp=2023-11-14T22:13:20Z level=WARN2 module=app::worker position="my worker.rs:99" message="handled req=7""#,
            r#" flag=true neg=-42 big_i=-170141183460469231731 big_u=340282366920938463463 ratio=1.5"#,
            r#" ch=x sp_ch=" " plain=ok eq="a=b" ep="0.0.0.0 port=8080""#,
            r#" list="[1, \"two\"]" map="{\"k\": 3}" raw="b\"hi\"" env=prod region="us east""#,
        ),
    );

    // Dynamic payload containing quotes and newlines exercises escaped formatting.
    let tag = "v1";
    let escaped = render(
        &layout,
        &RecordBuilder::new()
            .time(ts)
            .level(Level::Error)
            .module_path_static("app")
            .file_static("main.rs")
            .line(Some(1))
            .payload(format_args!("bad \"{tag}\"\nnext"))
            .build(),
        &(),
    );
    assert_eq!(
        escaped,
        r#"timestamp=2023-11-14T22:13:20Z level=ERROR module=app position=main.rs:1 message="bad \"v1\"\nnext""#,
    );
}

#[derive(Debug)]
struct FailingDiag;

impl Diagnostic for FailingDiag {
    fn visit(&self, _: &mut dyn Visitor) -> Result<(), Error> {
        Err(Error::new("diagnostic failure"))
    }
}

#[test]
fn logfmt_layout_surfaces_invalid_keys_out_of_range_timestamps_and_diag_errors() {
    let layout = LogfmtLayout::new().utc();
    let ts = SystemTime::UNIX_EPOCH;

    for bad_key in [
        "has space",
        "has=eq",
        "has\"quote",
        "has\nnewline",
        "has\0nul",
    ] {
        let kvs = [(Key::new(bad_key), Value::u64(1))];
        let record = RecordBuilder::new()
            .time(ts)
            .key_values(kvs.as_slice())
            .payload(format_args!("msg"))
            .build();
        let err = layout.format(&record, &(), &mut Vec::new()).unwrap_err();
        assert!(
            err.message().starts_with("key contains special chars:"),
            "unexpected error for {bad_key:?}: {}",
            err.message()
        );
    }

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
        .time(ts)
        .payload(format_args!("ok"))
        .build();
    let diag_err = layout
        .format(&valid_record, &FailingDiag, &mut Vec::new())
        .unwrap_err();
    assert_eq!(diag_err.message(), "diagnostic failure");

    // End-to-end pipeline routes both timestamp and invalid-key errors into `ErrorSink`.
    let errors = RecordingErrorSink::default();
    let sink = RecordingAppender::with_layout(layout);
    let logger = LoggerBuilder::new()
        .error_sink(errors.clone())
        .dispatch(|d| d.append(sink.clone()))
        .build();

    logger.log(&bad_ts_record);
    logforth::info!(logger, ["bad key" = 1], "dropped");
    logger.flush();

    assert!(sink.lines().is_empty());
    let recorded = errors.errors();
    assert_eq!(recorded.len(), 2);
    assert!(recorded[0].starts_with("failed to append record: invalid record timestamp"));
    assert!(recorded[1].starts_with("failed to append record: key contains special chars:"));
}
