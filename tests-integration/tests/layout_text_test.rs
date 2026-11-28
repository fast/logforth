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
use logforth::layout::TextLayout;
use logforth::layout::text::colored;
use logforth::layout::text::colored::Color;
use logforth::layout::text::jiff::tz::TimeZone;
use logforth::record::Level;
use logforth::record::Record;
use logforth::record::RecordBuilder;
use tests_integration::RecordingAppender;
use tests_integration::RecordingErrorSink;

fn render(layout: &TextLayout, record: &Record<'_>, diags: &dyn Diagnostic) -> String {
    let mut buf = Vec::new();
    layout.format(record, diags, &mut buf).unwrap();
    String::from_utf8(buf).unwrap()
}

#[test]
fn text_layout_formats_timestamps_structured_fields_and_location_toggles() {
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

    let base = TextLayout::new().timezone(TimeZone::UTC).no_color();
    let rendered = render(&base, &full, &diags);
    assert_eq!(
        rendered,
        "2023-11-14T22:13:20.123456+00:00   INFO app::http: http.rs:42 server started port=8080 env=prod",
    );

    // Custom `timestamp_format` matching the default ISO 8601 output and appending to an existing
    // caller buffer without clobbering prior bytes.
    let equivalent_custom = TextLayout::default()
        .timezone(TimeZone::UTC)
        .no_color()
        .timestamp_format(|t, tz| format!("{:.6}", t.display_with_offset(tz.to_offset(t))));
    assert_eq!(render(&equivalent_custom, &full, &diags), rendered);

    let epoch_secs = TextLayout::new()
        .no_color()
        .timestamp_format(|t, _| t.as_second().to_string());
    let mut prefixed = b"head|".to_vec();
    epoch_secs.format(&full, &diags, &mut prefixed).unwrap();
    assert_eq!(
        std::str::from_utf8(&prefixed).unwrap(),
        "head|1700000000   INFO app::http: http.rs:42 server started port=8080 env=prod",
    );

    // Source location toggles and unset `Record` metadata.
    assert_eq!(
        render(&base.clone().no_file(), &full, &()),
        "2023-11-14T22:13:20.123456+00:00   INFO app::http: server started port=8080",
    );
    assert_eq!(
        render(&base.clone().no_module_path(), &full, &()),
        "2023-11-14T22:13:20.123456+00:00   INFO http.rs:42 server started port=8080",
    );
    assert_eq!(
        render(&base.clone().no_module_path().no_file(), &full, &()),
        "2023-11-14T22:13:20.123456+00:00   INFO server started port=8080",
    );

    let unset_location = RecordBuilder::new()
        .time(ts)
        .level(Level::Info)
        .payload(format_args!("server started"))
        .build();
    assert_eq!(
        render(&base, &unset_location, &()),
        "2023-11-14T22:13:20.123456+00:00   INFO server started",
    );

    let file_without_line = full.to_builder().line(None).build();
    assert_eq!(
        render(&base, &file_without_line, &()),
        "2023-11-14T22:13:20.123456+00:00   INFO app::http: http.rs:0 server started port=8080",
    );
}

#[test]
fn text_layout_applies_default_and_custom_colors_across_all_twenty_four_levels() {
    struct ColorOverrideGuard;
    impl Drop for ColorOverrideGuard {
        fn drop(&mut self) {
            colored::control::unset_override();
        }
    }

    colored::control::set_override(true);
    let _guard = ColorOverrideGuard;

    let ts = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let default_colored = TextLayout::new()
        .timezone(TimeZone::UTC)
        .no_module_path()
        .no_file();

    let expected_default_bands = [
        (
            [Level::Trace, Level::Trace2, Level::Trace3, Level::Trace4],
            "35",
        ),
        (
            [Level::Debug, Level::Debug2, Level::Debug3, Level::Debug4],
            "34",
        ),
        (
            [Level::Info, Level::Info2, Level::Info3, Level::Info4],
            "32",
        ),
        (
            [Level::Warn, Level::Warn2, Level::Warn3, Level::Warn4],
            "33",
        ),
        (
            [Level::Error, Level::Error2, Level::Error3, Level::Error4],
            "31",
        ),
        (
            [Level::Fatal, Level::Fatal2, Level::Fatal3, Level::Fatal4],
            "91",
        ),
    ];

    for (levels, ansi_code) in expected_default_bands {
        for level in levels {
            let record = RecordBuilder::new()
                .time(ts)
                .level(level)
                .payload(format_args!("msg"))
                .build();
            let padded_name = format!("{:>6}", level.name());
            assert_eq!(
                render(&default_colored, &record, &()),
                format!(
                    "2023-11-14T22:13:20.000000+00:00 \x1B[{ansi_code}m{padded_name}\x1B[0m msg"
                ),
            );
        }
    }

    // Per-band color overrides and `no_color()` suppression even when `colored` override is forced.
    let custom_colored = TextLayout::new()
        .timezone(TimeZone::UTC)
        .no_module_path()
        .no_file()
        .fatal_color(Color::Cyan)
        .error_color(Color::BrightYellow)
        .warn_color(Color::BrightMagenta)
        .info_color(Color::AnsiColor(208))
        .debug_color(Color::BrightBlack)
        .trace_color(Color::BrightCyan);

    let custom_cases = [
        (Level::Fatal3, "36", "FATAL3"),
        (Level::Error2, "93", "ERROR2"),
        (Level::Warn4, "95", " WARN4"),
        (Level::Info, "38;5;208", "  INFO"),
        (Level::Debug, "90", " DEBUG"),
        (Level::Trace, "96", " TRACE"),
    ];
    for (level, ansi_code, padded_name) in custom_cases {
        let record = RecordBuilder::new()
            .time(ts)
            .level(level)
            .payload(format_args!("msg"))
            .build();
        assert_eq!(
            render(&custom_colored, &record, &()),
            format!("2023-11-14T22:13:20.000000+00:00 \x1B[{ansi_code}m{padded_name}\x1B[0m msg"),
        );
        assert_eq!(
            render(&custom_colored.clone().no_color(), &record, &()),
            format!("2023-11-14T22:13:20.000000+00:00 {padded_name} msg"),
        );
    }

    // Disabling `colored` globally suppresses ANSI sequences even when `no_color()` is not set.
    colored::control::set_override(false);
    let info_record = RecordBuilder::new()
        .time(ts)
        .level(Level::Info)
        .payload(format_args!("msg"))
        .build();
    assert_eq!(
        render(&default_colored, &info_record, &()),
        "2023-11-14T22:13:20.000000+00:00   INFO msg",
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
