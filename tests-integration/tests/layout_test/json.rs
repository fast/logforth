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

use logforth::context::Context;
use logforth::context::ContextFields;
use logforth::error::Error;
use logforth::kv;
use logforth::kv::Key;
use logforth::kv::LogValue;
use logforth::kv::Value;
use logforth::kv::Visitor;
use logforth::layout::Layout;
use logforth::layout::json::JsonLayout;
use logforth::layout::json::jiff::tz;
use logforth::layout::json::jiff::tz::TimeZone;
use logforth::record::Level;
use logforth::record::Message;
use logforth::record::RecordBuilder;
use tests_integration::FailingContext;
use tests_integration::format_record;

#[test]
fn json_layout_formats_timestamps_precisions_and_location_omission() {
    let ts = SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_700);
    let record = RecordBuilder::new(ts)
        .level(Level::Info)
        .module_path_static("app::http")
        .file_static("src/server/http.rs")
        .line(Some(42))
        .column(None)
        .message(Message::static_str("ready"))
        .build();

    let offset_utc = JsonLayout::new().timezone(TimeZone::UTC);
    assert_eq!(
        format_record(&offset_utc, &record, &()),
        r#"{"timestamp":"2023-11-14T22:13:20.123456+00:00","level":"INFO","module_path":"app::http","file":"src/server/http.rs","line":42,"message":"ready"}"#,
    );

    let zulu = offset_utc.clone().utc();
    let with_column = record.to_builder().column(Some(7)).build();
    assert_eq!(
        format_record(&zulu, &with_column, &()),
        r#"{"timestamp":"2023-11-14T22:13:20.123456Z","level":"INFO","module_path":"app::http","file":"src/server/http.rs","line":42,"column":7,"message":"ready"}"#,
    );

    let minus_five = zulu
        .clone()
        .timezone(tz::offset(-5).to_time_zone())
        .precision(9);
    let mut prefixed = b"head|".to_vec();
    minus_five.format(&record, &(), &mut prefixed).unwrap();
    assert_eq!(
        std::str::from_utf8(&prefixed).unwrap(),
        r#"head|{"timestamp":"2023-11-14T17:13:20.123456700-05:00","level":"INFO","module_path":"app::http","file":"src/server/http.rs","line":42,"message":"ready"}"#,
    );

    let precision_cases = [
        (0, "2023-11-14T22:13:20Z"),
        (9, "2023-11-14T22:13:20.123456700Z"),
    ];
    for (precision, expected_ts) in precision_cases {
        let layout = JsonLayout::default().utc().precision(precision);
        assert_eq!(
            format_record(&layout, &record, &()),
            format!(
                r#"{{"timestamp":"{expected_ts}","level":"INFO","module_path":"app::http","file":"src/server/http.rs","line":42,"message":"ready"}}"#
            ),
        );
    }

    let bare = RecordBuilder::new(ts).build();
    assert_eq!(
        format_record(&zulu, &bare, &()),
        r#"{"timestamp":"2023-11-14T22:13:20.123456Z","level":"INFO"}"#,
    );
    let empty = bare.to_builder().message(Message::static_str("")).build();
    assert_eq!(
        format_record(&zulu, &empty, &()),
        r#"{"timestamp":"2023-11-14T22:13:20.123456Z","level":"INFO","message":""}"#,
    );
}

#[test]
fn json_layout_streams_attributes_in_insertion_order_with_structured_values() {
    let ts = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let layout = JsonLayout::new().utc().precision(0);
    let ctx = ContextFields::new([("env", "prod"), ("region", "us-east-1")]);

    let nested_list = [Value::i64(1), Value::f64(f64::NAN), Value::str("ok")];
    let nested_map = [(Key::new("k"), Value::u64(3))];
    let bounds = kv::serde(&(i128::MIN, u128::MAX));
    let kvs = [
        (Key::new("zeta"), Value::u64(1)),
        (Key::new("alpha"), Value::bool(false)),
        (Key::new("none"), Value::none()),
        (Key::new("inf"), Value::f64(f64::INFINITY)),
        (Key::new("big_u"), Value::u128(u128::MAX)),
        (Key::new("big_i"), Value::i128(i128::MIN)),
        (Key::new("bytes"), Value::bytes(b"hi")),
        (Key::new("list"), Value::list(&nested_list)),
        (Key::new("map"), Value::map(&nested_map)),
        (Key::new("bounds"), bounds.log_value()),
    ];

    let req_id = 42u64;
    let out = format_record(
        &layout,
        &RecordBuilder::new(ts)
            .level(Level::Warn2)
            .module_path_static("app::worker")
            .file_static("src/worker.rs")
            .line(Some(99))
            .attributes(kvs.as_slice())
            .message(Message::from(format_args!(
                "handled \"req\" {req_id}\nnext"
            )))
            .build(),
        &ctx,
    );
    assert_eq!(
        out,
        concat!(
            r#"{"timestamp":"2023-11-14T22:13:20Z","level":"WARN2","module_path":"app::worker","file":"src/worker.rs","line":99,"message":"handled \"req\" 42\nnext","#,
            r#""attributes":{"zeta":1,"alpha":false,"none":null,"inf":null,"#,
            r#""big_u":340282366920938463463374607431768211455,"big_i":-170141183460469231731687303715884105728,"#,
            r#""bytes":[104,105],"list":[1,null,"ok"],"map":{"k":3},"#,
            r#""bounds":[-170141183460469231731687303715884105728,340282366920938463463374607431768211455]},"#,
            r#""context":{"env":"prod","region":"us-east-1"}}"#,
        ),
    );
}

#[derive(Debug)]
struct PartialFailingContext;

impl Context for PartialFailingContext {
    fn visit(&self, visitor: &mut dyn Visitor) -> Result<(), Error> {
        visitor.visit(Key::new("k"), Value::u64(1))?;
        Err(Error::new("partial context failure"))
    }
}

#[test]
fn json_layout_surfaces_errors() {
    let layout = JsonLayout::new().utc();
    let ts = SystemTime::UNIX_EPOCH;

    let out_of_range = SystemTime::UNIX_EPOCH + Duration::from_secs(300_000_000_000);
    let bad_ts_record = RecordBuilder::new(out_of_range)
        .message(Message::static_str("overflow"))
        .build();
    let mut buf = b"untouched".to_vec();
    assert!(layout.format(&bad_ts_record, &(), &mut buf).is_err());
    assert!(buf.starts_with(b"untouched"));
    buf.truncate(b"untouched".len());

    let valid_record = RecordBuilder::new(ts)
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
    buf.truncate(b"untouched".len());

    let mid_err = layout
        .format(&valid_record, &PartialFailingContext, &mut buf)
        .unwrap_err();
    assert_eq!(mid_err.message(), "partial context failure");
    assert!(buf.starts_with(b"untouched"));
}
