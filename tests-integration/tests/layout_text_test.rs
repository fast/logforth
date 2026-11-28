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

use logforth::Layout;
use logforth::diagnostic::StaticDiagnostic;
use logforth::kv::Key;
use logforth::kv::Value;
use logforth::layout::TextLayout;
use logforth::layout::text::jiff::tz::TimeZone;
use logforth::record::Level;
use logforth::record::Record;
use logforth::record::RecordBuilder;

fn render(layout: &TextLayout, record: &Record<'_>) -> String {
    let mut buf = Vec::new();
    layout.format(record, &(), &mut buf).unwrap();
    String::from_utf8(buf).unwrap()
}

#[test]
fn text_layout_omits_disabled_or_unset_segments_without_extra_whitespace() {
    let ts = SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_700);
    let full = RecordBuilder::new()
        .time(ts)
        .level(Level::Info)
        .module_path_static("app::http")
        .file_static("src/server/http.rs")
        .line(Some(42))
        .payload(format_args!("server started"))
        .build();

    let base = TextLayout::default().timezone(TimeZone::UTC).no_color();
    assert_eq!(
        render(&base, &full),
        "2023-11-14T22:13:20.123456+00:00   INFO app::http: http.rs:42 server started",
    );
    assert_eq!(
        render(&base.clone().no_file(), &full),
        "2023-11-14T22:13:20.123456+00:00   INFO app::http: server started",
    );
    assert_eq!(
        render(&base.clone().no_module_path(), &full),
        "2023-11-14T22:13:20.123456+00:00   INFO http.rs:42 server started",
    );
    assert_eq!(
        render(&base.clone().no_module_path().no_file(), &full),
        "2023-11-14T22:13:20.123456+00:00   INFO server started",
    );

    // Filename without line number omits `:0`.
    let without_line = full.to_builder().line(None).build();
    assert_eq!(
        render(&base, &without_line),
        "2023-11-14T22:13:20.123456+00:00   INFO app::http: http.rs server started",
    );

    // Empty module path and unset filename omit dangling `:` and `:line` placeholders.
    let empty_mod_dangling_line = full
        .to_builder()
        .module_path_static("")
        .file(None)
        .line(Some(42))
        .build();
    assert_eq!(
        render(&base, &empty_mod_dangling_line),
        "2023-11-14T22:13:20.123456+00:00   INFO server started",
    );

    // Empty static or dynamic payloads emit neither trailing spaces nor double spaces before kvs.
    let empty_str = "";
    let kvs = [(Key::new("port"), Value::u64(8080))];
    let diags = StaticDiagnostic::new([("env", "prod")]);
    assert_eq!(
        render(
            &base,
            &RecordBuilder::new()
                .time(ts)
                .level(Level::Info)
                .payload(format_args!("{empty_str}"))
                .build(),
        ),
        "2023-11-14T22:13:20.123456+00:00   INFO",
    );

    let mut kv_buf = Vec::new();
    base.format(
        &RecordBuilder::new()
            .time(ts)
            .level(Level::Info)
            .key_values(kvs.as_slice())
            .payload(format_args!("{empty_str}"))
            .build(),
        &diags,
        &mut kv_buf,
    )
    .unwrap();
    assert_eq!(
        std::str::from_utf8(&kv_buf).unwrap(),
        "2023-11-14T22:13:20.123456+00:00   INFO port=8080 env=prod",
    );

    // Empty custom `timestamp_format` omits the separator space ahead of the 6-char level column.
    let no_ts = TextLayout::default()
        .no_color()
        .no_module_path()
        .no_file()
        .timestamp_format(|_, _| String::new());
    assert_eq!(
        render(&no_ts, &full.to_builder().level(Level::Fatal2).build()),
        "FATAL2 server started",
    );
    assert_eq!(render(&no_ts, &full), "  INFO server started");
}
