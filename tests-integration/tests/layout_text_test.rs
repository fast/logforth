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
use logforth::layout::LogfmtLayout;
use logforth::layout::TextLayout;
use logforth::layout::json;
use logforth::layout::logfmt;
use logforth::layout::text::TimestampPrecision;
use logforth::layout::text::anstyle::Ansi256Color;
use logforth::layout::text::anstyle::AnsiColor;
use logforth::layout::text::anstyle::RgbColor;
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
fn text_layout_formats_timestamps_precisions_structured_fields_and_toggles() {
    let ts = SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_700);
    let kvs = [(Key::new("port"), Value::u64(8080))];
    let diags = StaticDiagnostic::new([("env", "prod")]);
    let full = RecordBuilder::new()
        .time(ts)
        .level(Level::Info)
        .module_path_static("app::http")
        .file_static("src/server/http.rs")
        .line(Some(42))
        .key_values(kvs.as_slice())
        .payload(format_args!("server started"))
        .build();

    // `timezone(TimeZone::UTC)` emits `+00:00`, whereas `utc()` emits `Z`, and the last call wins.
    let base_offset_utc = TextLayout::new().timezone(TimeZone::UTC).no_color();
    assert_eq!(
        render(&base_offset_utc, &full, &diags),
        "2023-11-14T22:13:20.123456+00:00   INFO app::http: http.rs:42 server started port=8080 env=prod",
    );

    let zulu = base_offset_utc.clone().utc();
    assert_eq!(
        render(&zulu, &full, &diags),
        "2023-11-14T22:13:20.123456Z   INFO app::http: http.rs:42 server started port=8080 env=prod",
    );

    let plus_eight = zulu
        .clone()
        .timezone(tz::offset(8).to_time_zone())
        .timestamp_precision(TimestampPrecision::Seconds);
    let mut prefixed = b"head|".to_vec();
    plus_eight.format(&full, &diags, &mut prefixed).unwrap();
    assert_eq!(
        std::str::from_utf8(&prefixed).unwrap(),
        "head|2023-11-15T06:13:20+08:00   INFO app::http: http.rs:42 server started port=8080 env=prod",
    );

    // Subsecond precisions (`Seconds`, `Millis`, `Micros`, `Nanos`).
    let precision_cases = [
        (TimestampPrecision::Seconds, "2023-11-14T22:13:20Z"),
        (TimestampPrecision::Millis, "2023-11-14T22:13:20.123Z"),
        (TimestampPrecision::Micros, "2023-11-14T22:13:20.123456Z"),
        (TimestampPrecision::Nanos, "2023-11-14T22:13:20.123456700Z"),
    ];
    for (precision, expected_ts) in precision_cases {
        let layout = TextLayout::default()
            .utc()
            .timestamp_precision(precision)
            .no_color()
            .no_module_path()
            .no_file();
        assert_eq!(
            render(&layout, &full, &()),
            format!("{expected_ts}   INFO server started port=8080"),
        );
    }

    // `no_timestamp()` omits both the timestamp and its trailing space without affecting alignment.
    let no_ts = TextLayout::new()
        .no_timestamp()
        .no_color()
        .no_module_path()
        .no_file();
    assert_eq!(
        render(&no_ts, &full, &()),
        "  INFO server started port=8080"
    );
    assert_eq!(
        render(&no_ts, &full.to_builder().level(Level::Fatal2).build(), &()),
        "FATAL2 server started port=8080",
    );

    // Source location toggles and unset `Record` metadata.
    assert_eq!(
        render(&base_offset_utc.clone().no_file(), &full, &()),
        "2023-11-14T22:13:20.123456+00:00   INFO app::http: server started port=8080",
    );
    assert_eq!(
        render(&base_offset_utc.clone().no_module_path(), &full, &()),
        "2023-11-14T22:13:20.123456+00:00   INFO http.rs:42 server started port=8080",
    );
    assert_eq!(
        render(
            &base_offset_utc.clone().no_module_path().no_file(),
            &full,
            &()
        ),
        "2023-11-14T22:13:20.123456+00:00   INFO server started port=8080",
    );

    let unset_location = RecordBuilder::new()
        .time(ts)
        .level(Level::Info)
        .payload(format_args!("server started"))
        .build();
    assert_eq!(
        render(&base_offset_utc, &unset_location, &()),
        "2023-11-14T22:13:20.123456+00:00   INFO server started",
    );

    let file_without_line = full.to_builder().line(None).build();
    assert_eq!(
        render(&base_offset_utc, &file_without_line, &()),
        "2023-11-14T22:13:20.123456+00:00   INFO app::http: http.rs:0 server started port=8080",
    );
}

#[test]
fn logfmt_and_json_layouts_share_unified_timezone_utc_and_precision_controls() {
    let ts = SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_700);
    let record = RecordBuilder::new()
        .time(ts)
        .level(Level::Info)
        .module_path_static("app")
        .file_static("src/main.rs")
        .line(Some(10))
        .payload(format_args!("ready"))
        .build();

    let logfmt_utc_ms = LogfmtLayout::new()
        .timezone(TimeZone::UTC)
        .utc()
        .timestamp_precision(logfmt::TimestampPrecision::Millis);
    assert_eq!(
        render(&logfmt_utc_ms, &record, &()),
        "timestamp=2023-11-14T22:13:20.123Z level=INFO module=app position=main.rs:10 message=ready",
    );

    let logfmt_offset_ns = logfmt_utc_ms
        .timezone(tz::offset(-5).to_time_zone())
        .timestamp_precision(logfmt::TimestampPrecision::Nanos);
    assert_eq!(
        render(&logfmt_offset_ns, &record, &()),
        "timestamp=2023-11-14T17:13:20.123456700-05:00 level=INFO module=app position=main.rs:10 message=ready",
    );

    let json_utc_sec = JsonLayout::new()
        .timezone(TimeZone::UTC)
        .utc()
        .timestamp_precision(json::TimestampPrecision::Seconds);
    assert_eq!(
        render(&json_utc_sec, &record, &()),
        r#"{"timestamp":"2023-11-14T22:13:20Z","level":"INFO","module_path":"app","file":"src/main.rs","line":10,"message":"ready"}"#,
    );

    let json_offset_us = json_utc_sec
        .timezone(TimeZone::UTC)
        .timestamp_precision(json::TimestampPrecision::Micros);
    assert_eq!(
        render(&json_offset_us, &record, &()),
        r#"{"timestamp":"2023-11-14T22:13:20.123456+00:00","level":"INFO","module_path":"app","file":"src/main.rs","line":10,"message":"ready"}"#,
    );
}

#[test]
fn text_layout_applies_default_and_custom_colors_across_all_twenty_four_levels() {
    let ts = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let default_colored = TextLayout::new()
        .timezone(TimeZone::UTC)
        .no_module_path()
        .no_file();

    let expected_default_bands = [
        (
            [Level::Trace, Level::Trace2, Level::Trace3, Level::Trace4],
            AnsiColor::Magenta.on_default(),
        ),
        (
            [Level::Debug, Level::Debug2, Level::Debug3, Level::Debug4],
            AnsiColor::Blue.on_default(),
        ),
        (
            [Level::Info, Level::Info2, Level::Info3, Level::Info4],
            AnsiColor::Green.on_default(),
        ),
        (
            [Level::Warn, Level::Warn2, Level::Warn3, Level::Warn4],
            AnsiColor::Yellow.on_default(),
        ),
        (
            [Level::Error, Level::Error2, Level::Error3, Level::Error4],
            AnsiColor::Red.on_default(),
        ),
        (
            [Level::Fatal, Level::Fatal2, Level::Fatal3, Level::Fatal4],
            AnsiColor::BrightRed.on_default(),
        ),
    ];

    for (levels, style) in expected_default_bands {
        for level in levels {
            let record = RecordBuilder::new()
                .time(ts)
                .level(level)
                .payload(format_args!("msg"))
                .build();
            let padded_name = format!("{:>6}", level.name());
            assert_eq!(
                render(&default_colored, &record, &()),
                format!("2023-11-14T22:13:20.000000+00:00 {style}{padded_name}{style:#} msg"),
            );
        }
    }

    // Per-band color overrides across 4-bit ANSI, 256-color, and 24-bit RGB schemes, plus
    // `no_color()` suppression.
    let custom_colored = TextLayout::new()
        .timezone(TimeZone::UTC)
        .no_module_path()
        .no_file()
        .fatal_color(AnsiColor::Cyan)
        .error_color(AnsiColor::BrightYellow)
        .warn_color(RgbColor(255, 128, 0))
        .info_color(Ansi256Color(208))
        .debug_color(AnsiColor::BrightBlack)
        .trace_color(AnsiColor::BrightCyan);

    let custom_cases = [
        (Level::Fatal3, AnsiColor::Cyan.on_default(), "FATAL3"),
        (
            Level::Error2,
            AnsiColor::BrightYellow.on_default(),
            "ERROR2",
        ),
        (Level::Warn4, RgbColor(255, 128, 0).on_default(), " WARN4"),
        (Level::Info, Ansi256Color(208).on_default(), "  INFO"),
        (Level::Debug, AnsiColor::BrightBlack.on_default(), " DEBUG"),
        (Level::Trace, AnsiColor::BrightCyan.on_default(), " TRACE"),
    ];
    for (level, style, padded_name) in custom_cases {
        let record = RecordBuilder::new()
            .time(ts)
            .level(level)
            .payload(format_args!("msg"))
            .build();
        assert_eq!(
            render(&custom_colored, &record, &()),
            format!("2023-11-14T22:13:20.000000+00:00 {style}{padded_name}{style:#} msg"),
        );
        assert_eq!(
            render(&custom_colored.clone().no_color(), &record, &()),
            format!("2023-11-14T22:13:20.000000+00:00 {padded_name} msg"),
        );
    }
}

#[derive(Debug)]
struct FailingDiag;

impl Diagnostic for FailingDiag {
    fn visit(&self, _: &mut dyn Visitor) -> Result<(), Error> {
        Err(Error::new("diagnostic failure"))
    }
}

#[test]
fn text_layout_surfaces_out_of_range_timestamp_and_diagnostic_errors_without_panicking() {
    let out_of_range = SystemTime::UNIX_EPOCH + Duration::from_secs(300_000_000_000);
    let bad_ts_record = RecordBuilder::new()
        .time(out_of_range)
        .payload(format_args!("overflow"))
        .build();

    let layout = TextLayout::new().timezone(TimeZone::UTC).no_color();
    let mut buf = b"untouched".to_vec();
    let err = layout.format(&bad_ts_record, &(), &mut buf).unwrap_err();
    assert_eq!(err.message(), "invalid record timestamp");
    assert_eq!(buf, b"untouched");

    // `no_timestamp()` skips `Timestamp::try_from` entirely.
    assert_eq!(
        render(
            &layout.clone().no_timestamp().no_module_path().no_file(),
            &bad_ts_record,
            &()
        ),
        "  INFO overflow",
    );

    let valid_record = RecordBuilder::new()
        .time(SystemTime::UNIX_EPOCH)
        .payload(format_args!("ok"))
        .build();
    let diag_err = layout
        .format(&valid_record, &FailingDiag, &mut Vec::new())
        .unwrap_err();
    assert_eq!(diag_err.message(), "diagnostic failure");

    // End-to-end pipeline routes timestamp formatting failures into `ErrorSink`.
    let errors = RecordingErrorSink::default();
    let sink = RecordingAppender::with_layout(layout);
    let logger = LoggerBuilder::new()
        .error_sink(errors.clone())
        .dispatch(|d| d.append(sink.clone()))
        .build();

    logger.log(&bad_ts_record);
    logger.flush();
    assert!(sink.lines().is_empty());
    let recorded = errors.errors();
    assert_eq!(recorded.len(), 1);
    assert!(
        recorded[0].starts_with("failed to append record: invalid record timestamp"),
        "unexpected error report: {}",
        recorded[0]
    );
}
