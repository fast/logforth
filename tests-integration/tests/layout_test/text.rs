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

use logforth::context::ContextFields;
use logforth::kv::Key;
use logforth::kv::Value;
use logforth::layout::Layout;
use logforth::layout::text::TextLayout;
use logforth::layout::text::anstyle::AnsiColor;
use logforth::layout::text::jiff::tz;
use logforth::layout::text::jiff::tz::TimeZone;
use logforth::record::Level;
use logforth::record::Message;
use logforth::record::RecordBuilder;
use tests_integration::FailingContext;
use tests_integration::format_record;

#[test]
fn text_layout_omits_separator_only_for_unset_messages() {
    let no_ts = TextLayout::new().no_timestamp();
    let base = RecordBuilder::now().build();
    let kvs = [(Key::new("port"), Value::u64(8080))];
    let ctx = ContextFields::new([("env", "prod")]);
    let empty = "";
    let message = format_args!("{empty}");
    let present = base.to_builder().message(Message::from(message)).build();
    for (record, separator) in [(base, ""), (present, " ")] {
        assert_eq!(
            format_record(&no_ts, &record, &()),
            format!("  INFO{separator}")
        );
        let located = record
            .to_builder()
            .module_path_static("app::http")
            .file_static("src/server/http.rs")
            .line(Some(42))
            .build();
        assert_eq!(
            format_record(&no_ts, &located, &()),
            format!("  INFO app::http: http.rs:42:0{separator}")
        );
        let fields = located.to_builder().attributes(kvs.as_slice()).build();
        assert_eq!(
            format_record(&no_ts, &fields, &ctx),
            format!("  INFO app::http: http.rs:42:0{separator} port=8080 env=prod")
        );
    }
}

#[test]
fn text_layout_formats_timestamps_precisions_structured_fields_and_toggles() {
    let ts = SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_700);
    let kvs = [(Key::new("port"), Value::u64(8080))];
    let ctx = ContextFields::new([("env", "prod")]);
    let full = RecordBuilder::new(ts)
        .level(Level::Info)
        .module_path_static("app::http")
        .file_static("src/server/http.rs")
        .line(Some(42))
        .column(Some(7))
        .attributes(kvs.as_slice())
        .message(Message::static_str("server started"))
        .build();

    // `timezone(TimeZone::UTC)` emits `+00:00`, whereas `utc()` emits `Z`, and the last call wins.
    let base_offset_utc = TextLayout::new().timezone(TimeZone::UTC);
    assert_eq!(
        format_record(&base_offset_utc, &full, &ctx),
        "2023-11-14T22:13:20.123456+00:00   INFO app::http: http.rs:42:7 server started port=8080 env=prod",
    );

    let zulu = base_offset_utc.clone().utc();
    assert_eq!(
        format_record(&zulu, &full, &ctx),
        "2023-11-14T22:13:20.123456Z   INFO app::http: http.rs:42:7 server started port=8080 env=prod",
    );

    let plus_eight = zulu
        .clone()
        .timezone(tz::offset(8).to_time_zone())
        .precision(0);
    let mut prefixed = b"head|".to_vec();
    plus_eight.format(&full, &ctx, &mut prefixed).unwrap();
    assert_eq!(
        std::str::from_utf8(&prefixed).unwrap(),
        "head|2023-11-15T06:13:20+08:00   INFO app::http: http.rs:42:7 server started port=8080 env=prod",
    );

    let precision_cases = [
        (0, "2023-11-14T22:13:20Z"),
        (9, "2023-11-14T22:13:20.123456700Z"),
    ];
    for (precision, expected_ts) in precision_cases {
        let layout = TextLayout::default()
            .utc()
            .precision(precision)
            .no_module_path()
            .no_file();
        assert_eq!(
            format_record(&layout, &full, &()),
            format!("{expected_ts}   INFO server started port=8080"),
        );
    }

    // `no_timestamp()` omits both the timestamp and its trailing space without affecting alignment.
    let no_ts = TextLayout::new().no_timestamp().no_module_path().no_file();
    assert_eq!(
        format_record(&no_ts, &full, &()),
        "  INFO server started port=8080"
    );
    assert_eq!(
        format_record(&no_ts, &full.to_builder().level(Level::Fatal2).build(), &()),
        "FATAL2 server started port=8080",
    );

    // Source location toggles and unset `Record` metadata.
    assert_eq!(
        format_record(&base_offset_utc.clone().no_file(), &full, &()),
        "2023-11-14T22:13:20.123456+00:00   INFO app::http: server started port=8080",
    );
    assert_eq!(
        format_record(&base_offset_utc.clone().no_module_path(), &full, &()),
        "2023-11-14T22:13:20.123456+00:00   INFO http.rs:42:7 server started port=8080",
    );
    assert_eq!(
        format_record(
            &base_offset_utc.clone().no_module_path().no_file(),
            &full,
            &()
        ),
        "2023-11-14T22:13:20.123456+00:00   INFO server started port=8080",
    );

    let unset_location = RecordBuilder::new(ts)
        .level(Level::Info)
        .message(Message::static_str("server started"))
        .build();
    assert_eq!(
        format_record(&base_offset_utc, &unset_location, &()),
        "2023-11-14T22:13:20.123456+00:00   INFO server started",
    );

    let file_without_coordinates = full.to_builder().line(None).column(None).build();
    assert_eq!(
        format_record(&base_offset_utc, &file_without_coordinates, &()),
        "2023-11-14T22:13:20.123456+00:00   INFO app::http: http.rs:0:0 server started port=8080",
    );
}

#[test]
fn text_layout_colors_levels_by_severity_band() {
    let layout = TextLayout::new().no_timestamp();
    let custom = layout
        .clone()
        .fatal_color(AnsiColor::Red)
        .error_color(AnsiColor::Yellow)
        .warn_color(AnsiColor::Green)
        .info_color(AnsiColor::Cyan)
        .debug_color(AnsiColor::Magenta)
        .trace_color(AnsiColor::Blue);
    let message = RecordBuilder::now()
        .message(Message::static_str("msg"))
        .build();
    for plain in [&layout, &custom, &custom.clone().color(true).color(false)] {
        assert_eq!(format_record(plain, &message, &()), "  INFO msg");
    }
    let layout = layout.color(true);
    let custom = custom.color(true);
    let cyan = layout.clone().info_color(AnsiColor::Cyan);
    for (layout, level, color) in [
        (&layout, Level::Info, AnsiColor::Green),
        (&cyan, Level::Info, AnsiColor::Cyan),
        (&custom, Level::Fatal2, AnsiColor::Red),
        (&custom, Level::Error2, AnsiColor::Yellow),
        (&custom, Level::Warn2, AnsiColor::Green),
        (&custom, Level::Info2, AnsiColor::Cyan),
        (&custom, Level::Debug2, AnsiColor::Magenta),
        (&custom, Level::Trace2, AnsiColor::Blue),
    ] {
        let record = message.to_builder().level(level).build();
        let style = color.on_default();
        let colored = format_record(layout, &record, &());
        assert_eq!(colored, format!("{style}{level:>6}{style:#} msg"));
    }
}

#[test]
fn text_layout_surfaces_out_of_range_timestamp_and_context_errors_without_panicking() {
    let out_of_range = SystemTime::UNIX_EPOCH + Duration::from_secs(300_000_000_000);
    let bad_ts_record = RecordBuilder::new(out_of_range)
        .message(Message::static_str("overflow"))
        .build();

    let layout = TextLayout::new().timezone(TimeZone::UTC);
    let mut buf = b"untouched".to_vec();
    assert!(layout.format(&bad_ts_record, &(), &mut buf).is_err());
    assert!(buf.starts_with(b"untouched"));
    buf.truncate(b"untouched".len());

    assert_eq!(
        format_record(
            &layout.clone().no_timestamp().no_module_path().no_file(),
            &bad_ts_record,
            &()
        ),
        "  INFO overflow",
    );

    let valid_record = RecordBuilder::new(SystemTime::UNIX_EPOCH)
        .message(Message::static_str("ok"))
        .build();
    let ctx_err = layout
        .format(
            &valid_record,
            &FailingContext::new("context failure"),
            &mut buf,
        )
        .unwrap_err();
    assert_eq!(ctx_err.message(), "context failure");
    assert!(buf.starts_with(b"untouched"));
}
