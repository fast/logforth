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

use std::cmp::Ordering;
use std::time::Duration;
use std::time::SystemTime;

use logforth::layout::json::JsonLayout;
use logforth_core::append::Testing;
use logforth_core::builder;
use logforth_core::context::Context;
use logforth_core::context::ContextFields;
use logforth_core::error::Error;
use logforth_core::filter::LevelFilter;
use logforth_core::kv::Key;
use logforth_core::kv::Value;
use logforth_core::layout::Layout;
use logforth_core::layout::PlainTextLayout;
use logforth_core::record::Level;
use logforth_core::record::Message;
use logforth_core::record::Record;
use logforth_core::record::RecordBuilder;
use tests_integration::FailingContext;
use tests_integration::RecordingErrorSink;

#[derive(Debug, PartialEq, Eq)]
struct RecordSnapshot {
    time: SystemTime,
    level: Level,
    module_path: Option<String>,
    file: Option<String>,
    filename: Option<String>,
    line: Option<u32>,
    column: Option<u32>,
    message: Option<String>,
    kvs: Vec<(String, String)>,
}

fn snapshot_record(record: &Record<'_>) -> RecordSnapshot {
    RecordSnapshot {
        time: record.time(),
        level: record.level(),
        module_path: record.module_path().map(str::to_owned),
        file: record.file().map(str::to_owned),
        filename: record.filename().map(str::to_owned),
        line: record.line(),
        column: record.column(),
        message: record.message().map(|message| message.to_string()),
        kvs: record
            .key_values()
            .iter()
            .map(|(k, v)| (k.as_str().to_owned(), v.to_string()))
            .collect(),
    }
}

#[test]
fn all_twenty_four_levels_preserve_severity_order_discriminants_and_parsing() {
    for (idx, level) in Level::ALL.into_iter().enumerate() {
        let expected_discriminant = u8::try_from(idx + 1).unwrap();
        assert_eq!(level as u8, expected_discriminant);
        if idx > 0 {
            assert!(Level::ALL[idx - 1] < level);
        }

        let name = level.name();
        assert_eq!(level.to_string(), name);

        assert_eq!(name.parse::<Level>().unwrap(), level);
        assert_eq!(name.to_ascii_lowercase().parse::<Level>().unwrap(), level);
    }
    assert_eq!(format!("{:>6}", Level::Info), "  INFO");

    for malformed in ["", "off", "all", "warning", "trace0", "trace5", "info "] {
        malformed.parse::<Level>().unwrap_err();
    }
}

#[test]
fn level_filter_predicates_partition_severity_space_consistently() {
    for level in Level::ALL {
        for (filter, expected) in [(LevelFilter::Off, false), (LevelFilter::All, true)] {
            assert_eq!(filter.test(level), expected);
            assert_eq!(filter.level_mask().contains(level), filter.test(level));
        }
    }

    for pivot in Level::ALL {
        for candidate in Level::ALL {
            let order = candidate.cmp(&pivot);
            for (filter, expected) in [
                (LevelFilter::Equal(pivot), order == Ordering::Equal),
                (LevelFilter::NotEqual(pivot), order != Ordering::Equal),
                (LevelFilter::MoreSevere(pivot), order == Ordering::Greater),
                (LevelFilter::MoreSevereEqual(pivot), order != Ordering::Less),
                (LevelFilter::MoreVerbose(pivot), order == Ordering::Less),
                (
                    LevelFilter::MoreVerboseEqual(pivot),
                    order != Ordering::Greater,
                ),
            ] {
                assert_eq!(
                    filter.level_mask().contains(candidate),
                    filter.test(candidate)
                );
                assert_eq!(
                    filter.test(candidate),
                    expected,
                    "{filter:?} at {candidate}"
                );
            }
        }
    }
}

#[test]
fn const_record_can_be_rebuilt_with_a_different_timestamp() {
    const RECORD: Record<'static> = RecordBuilder::new(SystemTime::UNIX_EPOCH)
        .level(Level::Warn)
        .build();

    let later = SystemTime::UNIX_EPOCH + Duration::from_secs(1);
    let rebuilt = RECORD.to_builder().time(later).build();
    assert_eq!(RECORD.time(), SystemTime::UNIX_EPOCH);
    assert_eq!(rebuilt.time(), later);
    assert_eq!(rebuilt.level(), Level::Warn);
}

#[test]
fn record_owned_round_trip_preserves_metadata_provenance_and_structured_fields() {
    let ts = SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 987_654_321);
    let dynamic_host = String::from("127.0.0.1");
    let kvs = [
        (Key::new("host"), Value::str(&dynamic_host)),
        (Key::new("env"), Value::static_str("prod")),
        (Key::new("port"), Value::u64(8080)),
    ];

    let static_record = RecordBuilder::new(ts)
        .level(Level::Warn2)
        .module_path_static("app::net")
        .file_static("src/net/listener.rs")
        .line(Some(77))
        .column(Some(12))
        .key_values(kvs.as_slice())
        .message(format_args!("static message"))
        .build();

    assert_eq!(static_record.module_path_static(), Some("app::net"));
    assert_eq!(static_record.file_static(), Some("src/net/listener.rs"));
    assert_eq!(static_record.filename(), Some("listener.rs"));
    assert_eq!(static_record.message_static(), Some("static message"));

    let expected_snapshot = snapshot_record(&static_record);
    let owned = static_record.to_owned();
    let reprojected = owned.as_record();
    assert_eq!(reprojected.module_path_static(), Some("app::net"));
    assert_eq!(reprojected.file_static(), Some("src/net/listener.rs"));
    assert_eq!(
        reprojected.key_values().get("env").unwrap().to_static_str(),
        Some("prod")
    );
    assert_eq!(
        reprojected
            .key_values()
            .get("host")
            .unwrap()
            .to_static_str(),
        None
    );
    assert_eq!(reprojected.message_static(), Some("static message"));
    assert_eq!(
        reprojected.message().unwrap().as_str(),
        Some("static message")
    );
    assert_eq!(snapshot_record(&reprojected), expected_snapshot);

    // Override via `to_builder` with non-static borrows and verify provenance and `'a` lifetimes.
    let dynamic_mod = String::from("dynamic::worker");
    let dynamic_file = String::from("dir/worker.rs");
    let check_rebuilt = |rebuilt: &Record<'_>| {
        assert_eq!(rebuilt.module_path_static(), None);
        assert_eq!(rebuilt.file_static(), None);
        assert_eq!(rebuilt.message_static(), None);

        let rebuilt_snapshot = snapshot_record(rebuilt);
        let owned = rebuilt.to_owned();
        let reprojected = owned.as_record();
        assert_eq!(reprojected.module_path_static(), None);
        assert_eq!(reprojected.file_static(), None);
        assert_eq!(reprojected.message_static(), None);
        assert_eq!(
            reprojected.message().unwrap().as_str(),
            Some("bound to 127.0.0.1")
        );
        assert_eq!(snapshot_record(&reprojected), rebuilt_snapshot);
    };
    check_rebuilt(
        &static_record
            .to_builder()
            .module_path(Some(&dynamic_mod))
            .file(Some(&dynamic_file))
            .line(None)
            .column(None)
            .message(format_args!("bound to {dynamic_host}"))
            .build(),
    );

    // `filename` and `key_values` borrow from `'a` rather than from `&Record`.
    let (borrowed_filename, borrowed_kvs) = {
        let temp = static_record
            .to_builder()
            .file(Some(&dynamic_file))
            .message(format_args!(""))
            .build();
        (temp.filename(), temp.key_values())
    };
    assert_eq!(borrowed_filename, Some("worker.rs"));
    assert_eq!(borrowed_kvs.get("port").unwrap().to_u64(), Some(8080));

    // Unset or root-only file paths produce `filename() == None`.
    let default_record = RecordBuilder::now().build();
    assert_eq!(default_record.filename(), None);
    assert!(default_record.message().is_none());
    assert_eq!(default_record.message_static(), None);
    let owned = default_record.to_owned();
    let reprojected = owned.as_record();
    assert!(reprojected.filename().is_none());
    assert!(reprojected.message().is_none());
    assert_eq!(
        RecordBuilder::now().file_static("/").build().filename(),
        None
    );
}

#[test]
fn messages_render_and_serialize_as_text() {
    let host = String::from("localhost");
    for message in [Message::str(&host), Message::from(host.as_str())] {
        assert_eq!(message.as_str(), Some(host.as_str()));
        assert_eq!(message.to_static_str(), None);
        assert_eq!(message.to_string(), host);
        assert_eq!(serde_json::to_value(message).unwrap(), host);
    }

    let args = format_args!("bound to {host}");
    for message in [Message::from_arguments(args), Message::from(args)] {
        assert_eq!(message.as_str(), None);
        assert_eq!(message.to_static_str(), None);
        assert_eq!(message.to_string(), "bound to localhost");
        assert_eq!(serde_json::to_value(message).unwrap(), "bound to localhost");
    }

    let record = RecordBuilder::now().message(args).build();
    let owned = record.to_owned();
    for view in [record, owned.as_record()] {
        let mut buf = Vec::new();
        JsonLayout::new().format(&view, &(), &mut buf).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&buf).unwrap();
        assert_eq!(json["message"], "bound to localhost");
    }
}

#[test]
fn string_messages_preserve_provenance_across_owned_snapshots() {
    let message = Message::static_str("ready");
    assert_eq!(message.to_static_str(), Some("ready"));
    let record = RecordBuilder::now().message_static("ready").build();
    let owned = record.to_owned();
    let view = owned.as_record();
    assert_eq!(view.message_static(), Some("ready"));
    assert_eq!(view.message().unwrap().as_str(), message.as_str());

    let text = String::from("ready");
    let borrowed = record.to_builder().message_str(Some(&text)).build();
    assert_eq!(borrowed.message_static(), None);
    let owned = borrowed.to_owned();
    drop(text);
    let view = owned.as_record();
    assert_eq!(view.message_static(), None);
    assert_eq!(view.message().unwrap().as_str(), Some("ready"));
    assert!(
        view.to_builder()
            .message_str(None)
            .build()
            .message()
            .is_none()
    );
}

#[test]
fn plain_text_layout_appends_to_existing_buffer_and_handles_pre_epoch_and_errors() {
    let ts = SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_700);
    let kvs = [
        (Key::new("port"), Value::u64(8080)),
        (Key::new("raw"), Value::bytes(b"\x00\nA")),
    ];
    let ctx = ContextFields::new([("env", "prod")]);
    let host = "0.0.0.0";

    let layout = PlainTextLayout::default();
    let mut direct_buf = b"prefix|".to_vec();
    let mut owned_buf = b"prefix|".to_vec();

    let mut format_both = |record: &Record<'_>| {
        layout.format(record, &ctx, &mut direct_buf).unwrap();
        layout
            .format(&record.to_owned().as_record(), &ctx, &mut owned_buf)
            .unwrap();
    };
    format_both(
        &RecordBuilder::new(ts)
            .level(Level::Info)
            .module_path_static("app::http")
            .file_static("src/server/http.rs")
            .line(Some(42))
            .column(Some(7))
            .key_values(kvs.as_slice())
            .message(format_args!("listening on {host}"))
            .build(),
    );

    let expected = "prefix|1700000000123456700   INFO app::http: http.rs:42:7 listening on 0.0.0.0 port=8080 raw=b\"\\0\\nA\" env=prod";
    assert_eq!(std::str::from_utf8(&direct_buf).unwrap(), expected);
    assert_eq!(direct_buf, owned_buf);

    let base = RecordBuilder::new(SystemTime::UNIX_EPOCH).build();
    let empty = "";
    let message = format_args!("{empty}");
    let present = base.to_builder().message(message).build();
    assert_eq!(
        present.to_owned().as_record().message().unwrap().as_str(),
        Some("")
    );
    for (record, expected) in [(base, "0   INFO"), (present, "0   INFO ")] {
        let mut buf = Vec::new();
        layout.format(&record, &(), &mut buf).unwrap();
        assert_eq!(buf, expected.as_bytes());

        buf.clear();
        let record = record.to_builder().key_values(&kvs[..1]).build();
        layout.format(&record, &ctx, &mut buf).unwrap();
        assert_eq!(buf, format!("{expected} port=8080 env=prod").as_bytes());
    }

    let file_only = RecordBuilder::new(SystemTime::UNIX_EPOCH)
        .file_static("src/server/http.rs")
        .build();
    let mut buf = Vec::new();
    layout.format(&file_only, &(), &mut buf).unwrap();
    assert_eq!(buf, b"0   INFO http.rs:0:0");

    // Pre-UNIX_EPOCH timestamps render as negative nanoseconds without panicking, and unset
    // location metadata is omitted cleanly without `: :0` placeholders.
    let pre_epoch = RecordBuilder::new(SystemTime::UNIX_EPOCH - Duration::from_micros(42))
        .level(Level::Error)
        .message(format_args!("clock skew"))
        .build();
    let mut pre_epoch_buf = Vec::new();
    layout
        .format(&pre_epoch, &(), &mut pre_epoch_buf)
        .expect("pre-epoch timestamp should format cleanly");
    assert_eq!(
        std::str::from_utf8(&pre_epoch_buf).unwrap(),
        "-42000  ERROR clock skew"
    );

    // Context visit errors propagate out of `PlainTextLayout::format`.
    let mut buf = b"prefix|".to_vec();
    let err = layout
        .format(
            &pre_epoch,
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
        buf.extend_from_slice(b"non-utf8:\xFF\xFE:");
        if let Some(message) = record.message() {
            buf.extend_from_slice(message.to_string().as_bytes());
        }
        Ok(())
    }
}

#[test]
fn testing_appender_handles_lossy_utf8_and_propagates_layout_errors() {
    let errors = RecordingErrorSink::default();
    let logger = builder()
        .error_sink(errors.clone())
        .append(Testing::default().layout(NonUtf8AndFallibleLayout))
        .build();

    logger.log(
        &RecordBuilder::now()
            .level(Level::Info)
            .message(format_args!("captured-by-test-harness"))
            .build(),
    );
    logger.log(
        &RecordBuilder::now()
            .level(Level::Error)
            .message(format_args!("triggers-layout-error"))
            .build(),
    );

    let reports = errors.errors();
    assert_eq!(reports.len(), 1);
    assert!(reports[0].contains("layout rejected record"));
}
