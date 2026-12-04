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

use std::error::Error as _;
use std::fmt;
use std::time::Duration;
use std::time::SystemTime;

use logforth::Layout;
use logforth::LoggerBuilder;
use logforth::diagnostic::StaticDiagnostic;
use logforth::kv::Key;
use logforth::kv::Value;
use logforth::layout::TextLayout;
use logforth::layout::text::anstyle::AnsiColor;
use logforth::layout::text::jiff::tz;
use logforth::layout::text::jiff::tz::TimeZone;
use logforth::record::Level;
use logforth::record::RecordBuilder;
use tests_integration::FailingDiagnostic;
use tests_integration::RecordingAppender;
use tests_integration::RecordingErrorSink;
use tests_integration::render_layout;

#[test]
fn text_layout_omits_separator_for_empty_payloads() {
    let layout = TextLayout::new().utc();
    let no_ts = layout.clone().no_timestamp();
    let base = RecordBuilder::new().build();
    let kvs = [(Key::new("port"), Value::u64(8080))];
    let diags = StaticDiagnostic::new([("env", "prod")]);
    let empty = "";
    let payload = format_args!("{empty}");
    for record in [base.to_builder().payload(payload).build(), base] {
        assert_eq!(render_layout(&no_ts, &record, &()), "  INFO");
        let located = record
            .to_builder()
            .module_path_static("app::http")
            .file_static("src/server/http.rs")
            .line(Some(42))
            .build();
        assert_eq!(
            render_layout(&no_ts, &located, &()),
            "  INFO app::http: http.rs:42:0"
        );
        let fields = located.to_builder().key_values(kvs.as_slice()).build();
        assert_eq!(
            render_layout(&no_ts, &fields, &diags),
            "  INFO app::http: http.rs:42:0 port=8080 env=prod"
        );
    }

    let sink = RecordingAppender::with_layout(layout);
    let logger = LoggerBuilder::new()
        .dispatch(|d| d.append(sink.clone()))
        .build();
    logforth::info!(logger, ["port" = 8080]);
    let lines = sink.lines();
    assert!(lines[0].ends_with(" port=8080"));
    assert!(!lines[0].ends_with("  port=8080"));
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
        .column(Some(7))
        .key_values(kvs.as_slice())
        .payload(format_args!("server started"))
        .build();

    // `timezone(TimeZone::UTC)` emits `+00:00`, whereas `utc()` emits `Z`, and the last call wins.
    let base_offset_utc = TextLayout::new().timezone(TimeZone::UTC);
    assert_eq!(
        render_layout(&base_offset_utc, &full, &diags),
        "2023-11-14T22:13:20.123456+00:00   INFO app::http: http.rs:42:7 server started port=8080 env=prod",
    );

    let zulu = base_offset_utc.clone().utc();
    assert_eq!(
        render_layout(&zulu, &full, &diags),
        "2023-11-14T22:13:20.123456Z   INFO app::http: http.rs:42:7 server started port=8080 env=prod",
    );

    let plus_eight = zulu
        .clone()
        .timezone(tz::offset(8).to_time_zone())
        .precision(0);
    let mut prefixed = b"head|".to_vec();
    plus_eight.format(&full, &diags, &mut prefixed).unwrap();
    assert_eq!(
        std::str::from_utf8(&prefixed).unwrap(),
        "head|2023-11-15T06:13:20+08:00   INFO app::http: http.rs:42:7 server started port=8080 env=prod",
    );

    // Subsecond precisions (`0`, `1`, `3`, `6`, `9`, and clamping `> 9`).
    let precision_cases = [
        (0, "2023-11-14T22:13:20Z"),
        (1, "2023-11-14T22:13:20.1Z"),
        (3, "2023-11-14T22:13:20.123Z"),
        (6, "2023-11-14T22:13:20.123456Z"),
        (9, "2023-11-14T22:13:20.123456700Z"),
        (12, "2023-11-14T22:13:20.123456700Z"),
    ];
    for (precision, expected_ts) in precision_cases {
        let layout = TextLayout::default()
            .utc()
            .precision(precision)
            .no_module_path()
            .no_file();
        assert_eq!(
            render_layout(&layout, &full, &()),
            format!("{expected_ts}   INFO server started port=8080"),
        );
    }

    // `no_timestamp()` omits both the timestamp and its trailing space without affecting alignment.
    let no_ts = TextLayout::new().no_timestamp().no_module_path().no_file();
    assert_eq!(
        render_layout(&no_ts, &full, &()),
        "  INFO server started port=8080"
    );
    assert_eq!(
        render_layout(&no_ts, &full.to_builder().level(Level::Fatal2).build(), &()),
        "FATAL2 server started port=8080",
    );

    // Source location toggles and unset `Record` metadata.
    assert_eq!(
        render_layout(&base_offset_utc.clone().no_file(), &full, &()),
        "2023-11-14T22:13:20.123456+00:00   INFO app::http: server started port=8080",
    );
    assert_eq!(
        render_layout(&base_offset_utc.clone().no_module_path(), &full, &()),
        "2023-11-14T22:13:20.123456+00:00   INFO http.rs:42:7 server started port=8080",
    );
    assert_eq!(
        render_layout(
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
        render_layout(&base_offset_utc, &unset_location, &()),
        "2023-11-14T22:13:20.123456+00:00   INFO server started",
    );

    let file_without_coordinates = full.to_builder().line(None).column(None).build();
    assert_eq!(
        render_layout(&base_offset_utc, &file_without_coordinates, &()),
        "2023-11-14T22:13:20.123456+00:00   INFO app::http: http.rs:0:0 server started port=8080",
    );
}

#[test]
fn text_layout_colors_levels_by_severity_band() {
    let layout = TextLayout::new().no_timestamp();
    let message = RecordBuilder::new().payload(format_args!("msg")).build();
    assert_eq!(render_layout(&layout, &message, &()), "  INFO msg");
    let colored = layout.clone().color(true);
    let custom = layout
        .clone()
        .fatal_color(AnsiColor::Red)
        .error_color(AnsiColor::Yellow)
        .warn_color(AnsiColor::Green)
        .info_color(AnsiColor::Cyan)
        .debug_color(AnsiColor::Magenta)
        .trace_color(AnsiColor::Blue);
    assert_eq!(render_layout(&custom, &message, &()), "  INFO msg");
    let custom = custom.color(true);
    let plain = custom.clone().color(false);
    let custom_after = colored.clone().info_color(AnsiColor::Cyan);
    if std::env::var_os("CLICOLOR_FORCE").is_none() {
        let file_layout = colored.clone().color_for(&tempfile::tempfile().unwrap());
        assert_eq!(render_layout(&file_layout, &message, &()), "  INFO msg");
    }
    for (layout, level, color) in [
        (&colored, Level::Info, AnsiColor::Green),
        (&custom_after, Level::Info2, AnsiColor::Cyan),
        (&custom, Level::Fatal2, AnsiColor::Red),
        (&custom, Level::Error2, AnsiColor::Yellow),
        (&custom, Level::Warn2, AnsiColor::Green),
        (&custom, Level::Info2, AnsiColor::Cyan),
        (&custom, Level::Debug2, AnsiColor::Magenta),
        (&custom, Level::Trace2, AnsiColor::Blue),
    ] {
        let record = message.to_builder().level(level).build();
        let style = color.on_default();
        let colored = render_layout(layout, &record, &());
        assert_eq!(colored, format!("{style}{level:>6}{style:#} msg"));
        assert_eq!(
            render_layout(&plain, &record, &()),
            format!("{level:>6} msg")
        );
    }
}

#[test]
fn text_layout_surfaces_out_of_range_timestamp_and_diagnostic_errors_without_panicking() {
    struct FailingDisplay;

    impl fmt::Display for FailingDisplay {
        fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
            Err(fmt::Error)
        }
    }

    let out_of_range = SystemTime::UNIX_EPOCH + Duration::from_secs(300_000_000_000);
    let bad_ts_record = RecordBuilder::new()
        .time(out_of_range)
        .payload(format_args!("overflow"))
        .build();

    let layout = TextLayout::new().timezone(TimeZone::UTC);
    let mut buf = b"untouched".to_vec();
    assert!(layout.format(&bad_ts_record, &(), &mut buf).is_err());
    assert_eq!(buf, b"untouched");

    assert_eq!(
        render_layout(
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
        .format(
            &valid_record,
            &FailingDiagnostic::new("diagnostic failure"),
            &mut buf,
        )
        .unwrap_err();
    assert_eq!(diag_err.message(), "diagnostic failure");
    assert_eq!(buf, b"untouched");

    // End-to-end pipeline routes timestamp formatting failures into `ErrorSink`.
    let errors = RecordingErrorSink::default();
    let sink = RecordingAppender::with_layout(layout.clone());
    let logger = LoggerBuilder::new()
        .error_sink(errors.clone())
        .dispatch(|d| d.append(sink.clone()))
        .build();

    logger.log(&bad_ts_record);

    let kvs = [(Key::new("field"), Value::display(&FailingDisplay))];
    let payload = format_args!("{FailingDisplay}");
    for record in [
        RecordBuilder::new().payload(payload).build(),
        RecordBuilder::new().key_values(kvs.as_slice()).build(),
    ] {
        let err = layout.format(&record, &(), &mut buf).unwrap_err();
        assert!(err.source().is_some());
        assert_eq!(buf, b"untouched");
        logger.log(&record);
    }
    logger.flush();
    assert!(sink.lines().is_empty());
    assert_eq!(errors.errors().len(), 3);
}
