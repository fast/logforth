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

use std::cell::Cell;
use std::time::Duration;
use std::time::SystemTime;

use logforth_core::append::Append;
use logforth_core::append::Testing;
use logforth_core::context::Context;
use logforth_core::context::ContextFields;
use logforth_core::error::Error;
use logforth_core::filter::LevelFilter;
use logforth_core::kv;
use logforth_core::kv::Key;
use logforth_core::kv::Value;
use logforth_core::layout::Layout;
use logforth_core::layout::PlainTextLayout;
use logforth_core::record::Level;
use logforth_core::record::Message;
use logforth_core::record::Record;
use logforth_core::record::RecordBuilder;
use tests_integration::FailingContext;
use tests_integration::format_record;

#[test]
fn levels_round_trip_in_severity_order() {
    for (number, level) in (1..=24).zip(Level::ALL) {
        assert_eq!(level as u8, number);
        assert_eq!(level.to_string().parse::<Level>().unwrap(), level);
        assert_eq!(
            level.name().to_ascii_lowercase().parse::<Level>().unwrap(),
            level
        );
    }
    assert_eq!(format!("{:>6}", Level::Info), "  INFO");

    for malformed in ["", "off", "all", "warning", "trace0", "trace5", "info "] {
        malformed.parse::<Level>().unwrap_err();
    }
}

#[test]
fn level_masks_match_filter_predicates_at_every_threshold() {
    for pivot in Level::ALL {
        for level in Level::ALL {
            for (filter, expected) in [
                (LevelFilter::Equal(pivot), level == pivot),
                (LevelFilter::NotEqual(pivot), level != pivot),
                (LevelFilter::MoreSevere(pivot), level > pivot),
                (LevelFilter::MoreSevereEqual(pivot), level >= pivot),
                (LevelFilter::MoreVerbose(pivot), level < pivot),
                (LevelFilter::MoreVerboseEqual(pivot), level <= pivot),
            ] {
                assert_eq!(filter.test(level), expected, "{filter:?} at {level}");
                assert_eq!(
                    filter.level_mask().contains(level),
                    expected,
                    "{filter:?} at {level}"
                );
            }
        }
    }
}

#[test]
fn snapshots_keep_static_borrows_and_capture_local_text() {
    let snapshot = {
        let file = String::from("src/server/http.rs");
        let text = String::from("listening");
        let attrs = [(Key::new("port"), Value::u64(8080))];
        let source = RecordBuilder::now()
            .message(Message::borrowed(&text))
            .build();
        let base = RecordBuilder::now()
            .event_name_static("server.listening")
            .module_path_static("app::http")
            .file_static("src/main.rs")
            .attributes(&attrs)
            .build();
        let record = base
            .to_builder()
            .file(Some(&file))
            .message(source.message())
            .build();
        assert_eq!(record.message().unwrap().as_str(), Some(text.as_str()));
        record.to_owned()
    };

    let record = snapshot.as_record();
    assert_eq!(record.event_name_static(), Some("server.listening"));
    assert_eq!(
        record.to_builder().event_name(None).build().event_name(),
        None
    );
    assert_eq!(record.module_path_static(), Some("app::http"));
    assert_eq!(record.file(), Some("src/server/http.rs"));
    assert_eq!(record.file_static(), None);
    assert_eq!(
        record.attributes().get("port").unwrap().to_u64(),
        Some(8080)
    );
    let message = record.message().unwrap();
    assert_eq!(message.as_str(), Some("listening"));
    assert_eq!(message.to_static_str(), None);
}

#[test]
fn static_messages_remain_borrowable_before_and_after_capture() {
    for message in [
        Message::new("ready"),
        Message::from_args(format_args!("ready")),
    ] {
        assert_eq!(message.as_str(), Some("ready"));
        assert_eq!(message.to_static_str(), Some("ready"));
        let snapshot = RecordBuilder::now().message(message).build().to_owned();
        assert_eq!(
            snapshot
                .as_record()
                .message()
                .and_then(Message::to_static_str),
            Some("ready")
        );
    }
}

#[test]
fn inspecting_a_message_defers_formatting_until_capture() {
    let phase = Cell::new("queued");
    let current = kv::lazy(|| phase.get());
    let args = format_args!("job {current}");
    let record = RecordBuilder::now()
        .message(Message::from_args(args))
        .build();
    let message = record.message().unwrap();
    assert_eq!(message.as_str(), None);
    assert_eq!(message.to_static_str(), None);

    phase.set("running");
    let snapshot = record.to_owned();
    assert_eq!(
        snapshot.as_record().message().unwrap().as_str(),
        Some("job running")
    );
}

#[test]
fn plain_text_preserves_the_buffer_and_renders_snapshots_like_live_records() {
    let time = SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_700);
    let attrs = [
        (Key::new("port"), Value::u64(8080)),
        (Key::new("raw"), Value::bytes(b"\x00\nA")),
    ];
    let ctx = ContextFields::new([("env", "prod")]);
    let host = "0.0.0.0";
    let args = format_args!("listening on {host}");
    let record = RecordBuilder::new(time)
        .level(Level::Warn)
        .event_name_static("server.listening")
        .module_path_static("app::http")
        .file_static("src/server/http.rs")
        .line(Some(42))
        .column(Some(7))
        .attributes(&attrs)
        .message(Message::from_args(args))
        .build();
    let snapshot = record.to_owned();
    for record in [&record, &snapshot.as_record()] {
        let mut buf = b"prefix|".to_vec();
        PlainTextLayout::default()
            .format(record, &ctx, &mut buf)
            .unwrap();
        assert_eq!(
            buf,
            br#"prefix|1700000000123456700   WARN [server.listening] app::http: http.rs:42:7 listening on 0.0.0.0 port=8080 raw=b"\0\nA" env=prod"#
        );
    }
}

#[test]
fn clearing_an_empty_message_removes_its_separator() {
    let empty = RecordBuilder::new(SystemTime::UNIX_EPOCH)
        .message(Message::new(""))
        .build();
    let cleared = empty.to_builder().message(None).build();
    let layout = PlainTextLayout::default();
    for (record, expected) in [(empty, "0   INFO "), (cleared, "0   INFO")] {
        assert_eq!(
            format_record(&layout, &record.to_owned().as_record(), &()),
            expected
        );
    }
}

#[test]
fn plain_text_supports_pre_epoch_timestamps_and_propagates_context_errors() {
    let record = RecordBuilder::new(SystemTime::UNIX_EPOCH - Duration::from_micros(42))
        .level(Level::Error)
        .file_static("src/server/http.rs")
        .build();
    let layout = PlainTextLayout::default();
    assert_eq!(
        format_record(&layout, &record, &()),
        "-42000  ERROR http.rs:0:0"
    );

    let mut buf = b"prefix|".to_vec();
    let err = layout
        .format(
            &record,
            &FailingContext::new("context unavailable"),
            &mut buf,
        )
        .unwrap_err();
    assert_eq!(err.message(), "context unavailable");
    assert!(buf.starts_with(b"prefix|"));
}

#[derive(Debug)]
struct NonUtf8AndFallibleLayout;

impl Layout for NonUtf8AndFallibleLayout {
    fn format(&self, record: &Record, _: &dyn Context, buf: &mut Vec<u8>) -> Result<(), Error> {
        if record.level() == Level::Error {
            return Err(Error::new("layout rejected record"));
        }
        buf.push(0xff);
        Ok(())
    }
}

#[test]
fn testing_appender_handles_lossy_utf8_and_propagates_layout_errors() {
    let appender = Testing::new().layout(NonUtf8AndFallibleLayout);
    let record = RecordBuilder::now().build();
    appender.append(&record, &()).unwrap();
    let error = record.to_builder().level(Level::Error).build();
    assert_eq!(
        appender.append(&error, &()).unwrap_err().message(),
        "layout rejected record"
    );
}
