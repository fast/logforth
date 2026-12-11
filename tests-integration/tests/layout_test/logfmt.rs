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

use logforth::diagnostic::StaticDiagnostic;
use logforth::kv::Key;
use logforth::kv::Value;
use logforth::layout::Layout;
use logforth::layout::logfmt::LogfmtLayout;
use logforth::layout::logfmt::jiff::tz;
use logforth::layout::logfmt::jiff::tz::TimeZone;
use logforth::record::Level;
use logforth::record::RecordBuilder;
use tests_integration::FailingDiagnostic;
use tests_integration::render_layout;

#[test]
fn logfmt_layout_formats_timestamps_precisions_and_location_omission() {
    let ts = SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_700);
    let record = RecordBuilder::new()
        .time(ts)
        .level(Level::Info)
        .module_path_static("app::http")
        .file_static("src/server/http.rs")
        .line(Some(42))
        .column(Some(7))
        .payload(format_args!("ready"))
        .build();

    let offset_utc = LogfmtLayout::new().timezone(TimeZone::UTC);
    assert_eq!(
        render_layout(&offset_utc, &record, &()),
        "timestamp=2023-11-14T22:13:20.123456+00:00 level=INFO module=app::http position=http.rs:42:7 message=ready",
    );

    let zulu = offset_utc.clone().utc();
    assert_eq!(
        render_layout(&zulu, &record, &()),
        "timestamp=2023-11-14T22:13:20.123456Z level=INFO module=app::http position=http.rs:42:7 message=ready",
    );

    let named = record.to_builder().event_name(Some("http.ready")).build();
    assert_eq!(
        render_layout(&zulu, &named, &()),
        "timestamp=2023-11-14T22:13:20.123456Z level=INFO event_name=http.ready module=app::http position=http.rs:42:7 message=ready",
    );

    let kvs = [(Key::new("port"), Value::u64(8080))];
    let fields = RecordBuilder::new()
        .time(ts)
        .level(Level::Info)
        .key_values(kvs.as_slice())
        .build();
    let named = fields.to_builder().event_name(Some("server.ready")).build();
    assert_eq!(
        render_layout(&zulu, &named, &()),
        "timestamp=2023-11-14T22:13:20.123456Z level=INFO event_name=server.ready message= port=8080",
    );
    assert_eq!(
        render_layout(&zulu, &fields, &()),
        "timestamp=2023-11-14T22:13:20.123456Z level=INFO message= port=8080",
    );

    let minus_five = zulu
        .clone()
        .timezone(tz::offset(-5).to_time_zone())
        .precision(9);
    let mut prefixed = b"head|".to_vec();
    minus_five.format(&record, &(), &mut prefixed).unwrap();
    assert_eq!(
        std::str::from_utf8(&prefixed).unwrap(),
        "head|timestamp=2023-11-14T17:13:20.123456700-05:00 level=INFO module=app::http position=http.rs:42:7 message=ready",
    );

    let precision_cases = [
        (0, "2023-11-14T22:13:20Z"),
        (9, "2023-11-14T22:13:20.123456700Z"),
    ];
    for (precision, expected_ts) in precision_cases {
        let layout = LogfmtLayout::default().utc().precision(precision);
        assert_eq!(
            render_layout(&layout, &record, &()),
            format!(
                "timestamp={expected_ts} level=INFO module=app::http position=http.rs:42:7 message=ready"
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
        render_layout(&zulu, &unset_location, &()),
        "timestamp=2023-11-14T22:13:20.123456Z level=INFO message=ready",
    );

    let file_without_coordinates = record
        .to_builder()
        .module_path(None)
        .line(None)
        .column(None)
        .build();
    assert_eq!(
        render_layout(&zulu, &file_without_coordinates, &()),
        "timestamp=2023-11-14T22:13:20.123456Z level=INFO position=http.rs:0:0 message=ready",
    );
}

#[test]
fn logfmt_layout_maps_record_values_and_diagnostics() {
    let ts = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let layout = LogfmtLayout::new().utc().precision(0);
    let diags = StaticDiagnostic::new([("env", "prod")]);

    let list = [Value::i64(1), Value::str("two")];
    let kvs = [
        (Key::new("none_val"), Value::none()),
        (Key::new("null_str"), Value::str("null")),
        (Key::new("character"), Value::char('x')),
        (Key::new("list"), Value::list(&list)),
    ];

    let out = render_layout(
        &layout,
        &RecordBuilder::new()
            .time(ts)
            .level(Level::Warn2)
            .module_path_static("app::worker")
            .file_static("src/my worker.rs")
            .line(Some(99))
            .key_values(kvs.as_slice())
            .payload(format_args!("failed"))
            .build(),
        &diags,
    );
    assert_eq!(
        out,
        concat!(
            r#"timestamp=2023-11-14T22:13:20Z level=WARN2 module=app::worker position="my worker.rs:99:0" message=failed"#,
            r#" none_val=null null_str="null" character=x list="[1, \"two\"]" env=prod"#,
        ),
    );
}

#[test]
fn logfmt_layout_rejects_empty_keys_and_surfaces_timestamp_and_diag_errors() {
    let layout = LogfmtLayout::new().utc();
    let ts = SystemTime::UNIX_EPOCH;

    let mut buf = b"untouched".to_vec();
    let kvs = [(Key::new(" = "), Value::u64(1))];
    let record = RecordBuilder::new()
        .time(ts)
        .key_values(kvs.as_slice())
        .payload(format_args!("msg"))
        .build();
    assert!(layout.format(&record, &(), &mut buf).is_err());
    assert!(buf.starts_with(b"untouched"));
    buf.truncate(b"untouched".len());

    let out_of_range = SystemTime::UNIX_EPOCH + Duration::from_secs(300_000_000_000);
    let bad_ts_record = RecordBuilder::new()
        .time(out_of_range)
        .payload(format_args!("overflow"))
        .build();
    assert!(layout.format(&bad_ts_record, &(), &mut buf).is_err());
    assert!(buf.starts_with(b"untouched"));
    buf.truncate(b"untouched".len());

    let valid_record = RecordBuilder::new()
        .time(ts)
        .payload(format_args!("ok"))
        .build();
    assert!(
        layout
            .format(
                &valid_record,
                &FailingDiagnostic::new("diagnostic failure"),
                &mut buf
            )
            .is_err()
    );
    assert!(buf.starts_with(b"untouched"));
}
