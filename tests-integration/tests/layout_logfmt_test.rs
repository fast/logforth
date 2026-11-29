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
fn logfmt_layout_formats_timestamps_precisions_and_location_omission() {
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

    // Unset `module_path` and `filename` omit `module` and `position` instead of empty/`:0` fields.
    let unset_location = RecordBuilder::new()
        .time(ts)
        .level(Level::Info)
        .payload(format_args!("ready"))
        .build();
    assert_eq!(
        render(&zulu, &unset_location, &()),
        "timestamp=2023-11-14T22:13:20.123456Z level=INFO message=ready",
    );

    let file_without_line = record.to_builder().module_path(None).line(None).build();
    assert_eq!(
        render(&zulu, &file_without_line, &()),
        "timestamp=2023-11-14T22:13:20.123456Z level=INFO position=http.rs:0 message=ready",
    );
}

struct Endpoint(&'static str, u16);

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} port={}", self.0, self.1)
    }
}

struct NullDisplay;

impl fmt::Display for NullDisplay {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("null")
    }
}

#[test]
fn logfmt_layout_aligns_quoting_escaping_null_and_key_sanitization_with_go_logfmt() {
    let ts = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let layout = LogfmtLayout::new().utc().precision(0);
    let diags = StaticDiagnostic::new([("env", "prod"), ("bad diag=key", "us east")]);

    let endpoint = Endpoint("0.0.0.0", 8080);
    let null_disp = NullDisplay;
    let list = [Value::i64(1), Value::str("two")];
    let map = [(Key::new("k"), Value::u64(3))];
    let kvs = [
        (Key::new("none_val"), Value::none()),
        (Key::new("null_str"), Value::str("null")),
        (Key::new("null_disp"), Value::display(&null_disp)),
        (Key::new("empty_str"), Value::str("")),
        (Key::new("flag"), Value::bool(true)),
        (Key::new("neg"), Value::i64(-42)),
        (Key::new("big_i"), Value::i128(-170_141_183_460_469_231_731)),
        (Key::new("big_u"), Value::u128(340_282_366_920_938_463_463)),
        (Key::new("ratio"), Value::f64(1.5)),
        (Key::new("ch"), Value::char('x')),
        (Key::new("sp_ch"), Value::char(' ')),
        (Key::new("win_path"), Value::str(r"C:\app\bin")),
        (Key::new("quoted_path"), Value::str(r"C:\Program Files\App")),
        (Key::new("apostrophe"), Value::str("can't connect")),
        (Key::new("utf8_msg"), Value::str("请求 成功")),
        (Key::new("fullwidth_ws"), Value::str("东京\u{3000}大阪")),
        (
            Key::new("ctrl"),
            Value::str("a\tb\rc\nd\x00\x1b\x7f\u{0085}"),
        ),
        (Key::new("eq"), Value::str("a=b")),
        (Key::new("ep"), Value::display(&endpoint)),
        (Key::new("list"), Value::list(&list)),
        (Key::new("map"), Value::map(&map)),
        (Key::new("raw"), Value::bytes(b"hi")),
        (Key::new(" spaced \"key\"\n="), Value::u64(9)),
        (Key::new("全角\u{3000}键"), Value::u64(1)),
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
            .payload(format_args!("can't handle req={req_id}"))
            .build(),
        &diags,
    );
    assert_eq!(
        out,
        concat!(
            r#"timestamp=2023-11-14T22:13:20Z level=WARN2 module=app::worker position="my worker.rs:99" message="can't handle req=7""#,
            r#" none_val=null null_str="null" null_disp="null" empty_str="#,
            r#" flag=true neg=-42 big_i=-170141183460469231731 big_u=340282366920938463463 ratio=1.5"#,
            r#" ch=x sp_ch=" " win_path=C:\app\bin quoted_path="C:\\Program Files\\App""#,
            r#" apostrophe="can't connect" utf8_msg="请求 成功" fullwidth_ws="东京　大阪" ctrl="a\tb\rc\nd\u0000\u001b\u007f\u0085""#,
            r#" eq="a=b" ep="0.0.0.0 port=8080""#,
            r#" list="[1, \"two\"]" map="{\"k\": 3}" raw="b\"hi\"" spacedkey=9 全角键=1 baddiagkey="us east" env=prod"#,
        ),
    );

    // Dynamic payload containing quotes, backslashes, and control bytes exercises
    // `write_display_value` escaping.
    let tag = "v1\\rc";
    let escaped = render(
        &layout,
        &RecordBuilder::new()
            .time(ts)
            .level(Level::Error)
            .payload(format_args!("it's \"{tag}\"\n\x1b"))
            .build(),
        &(),
    );
    assert_eq!(
        escaped,
        r#"timestamp=2023-11-14T22:13:20Z level=ERROR message="it's \"v1\\rc\"\n\u001b""#,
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
fn logfmt_layout_rejects_empty_keys_and_surfaces_timestamp_and_diag_errors() {
    let layout = LogfmtLayout::new().utc();
    let ts = SystemTime::UNIX_EPOCH;

    for empty_after_strip in ["", "   ", "===\"\"=", "\n\t\0\x7f", "\u{3000}\u{00a0}"] {
        let kvs = [(Key::new(empty_after_strip), Value::u64(1))];
        let record = RecordBuilder::new()
            .time(ts)
            .key_values(kvs.as_slice())
            .payload(format_args!("msg"))
            .build();
        let err = layout.format(&record, &(), &mut Vec::new()).unwrap_err();
        assert!(
            err.message()
                .starts_with("logfmt key is empty after stripping invalid chars:"),
            "unexpected error for {empty_after_strip:?}: {}",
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

    // End-to-end pipeline sanitizes dirty keys while routing empty-key and timestamp errors to
    // `ErrorSink`.
    let errors = RecordingErrorSink::default();
    let sink = RecordingAppender::with_layout(layout);
    let logger = LoggerBuilder::new()
        .error_sink(errors.clone())
        .dispatch(|d| d.append(sink.clone()))
        .build();

    logger.log(&bad_ts_record);
    logforth::info!(logger, ["" = 1], "dropped");
    logforth::info!(logger, ["dirty key" = 42], "kept");
    logger.flush();

    let lines = sink.lines();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].ends_with(" message=kept dirtykey=42"));

    let recorded = errors.errors();
    assert_eq!(recorded.len(), 2);
    assert!(recorded[0].starts_with("failed to append record: invalid record timestamp"));
    assert!(recorded[1].starts_with(
        "failed to append record: logfmt key is empty after stripping invalid chars:"
    ));
}
