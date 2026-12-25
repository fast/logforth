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

use std::borrow::Cow;
use std::cell::Cell;
use std::cell::LazyCell;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::fmt;

use logforth_core::context::Context;
use logforth_core::context::ContextFields;
use logforth_core::error::Error;
use logforth_core::filter::Filter;
use logforth_core::filter::FilterResult;
use logforth_core::filter::LevelHint;
use logforth_core::kv;
use logforth_core::kv::Fields;
use logforth_core::kv::Key;
use logforth_core::kv::LogValue;
use logforth_core::kv::Value;
use logforth_core::kv::ValueOwned;
use logforth_core::kv::ValueView;
use logforth_core::record::Level;
use logforth_core::record::Message;
use logforth_core::record::Record;
use logforth_core::record::RecordBuilder;
use serde::Serialize;
use tests_integration::RecordingAppender;

#[test]
fn keys_compare_by_text_and_preserve_static_borrows() {
    let name = String::from("service.name");
    let borrowed = Key::borrowed(&name);
    let literal = Key::new("service.name");
    let by_key = HashMap::from([(literal, 1)]);
    assert_eq!(by_key.get(&borrowed), Some(&1));
    assert_eq!(by_key.get(name.as_str()), Some(&1));

    let owned = BTreeMap::from([(borrowed.to_owned(), 2)]);
    assert_eq!(owned.get(name.as_str()), Some(&2));
    assert_eq!(
        literal.to_owned().as_key().to_static_str(),
        Some("service.name")
    );
    assert_eq!(borrowed.to_owned().as_key().to_static_str(), None);
}

#[test]
fn string_views_retain_static_borrows_when_forwarded_and_snapshotted() {
    let text = String::from("GET");
    for (direct, expected) in [
        (Value::static_str("GET"), Some("GET")),
        (Value::str(&text), None),
    ] {
        let owned = direct.to_owned();
        let lazy = kv::lazy(|| direct.to_owned());
        for value in [direct, owned.as_value(), lazy.log_value()] {
            let ValueView::Str(s) = value.view() else {
                panic!("expected a string");
            };
            assert_eq!(s.as_str(), text);
            assert_eq!(s.to_static_str(), expected);
            assert_eq!(s.log_value().to_static_str(), expected);
            assert_eq!(matches!(s.to_cow(), Cow::Borrowed(_)), expected.is_some());
            assert_eq!(value.to_cow().as_deref(), Some(text.as_str()));
        }
    }
}

#[test]
fn container_views_forward_borrowed_and_owned_fields_without_losing_types() {
    let tag = String::from("retry");
    let tags = [Value::static_str("http"), Value::str(&tag)];
    let fields = [
        (Key::new("id"), Value::u64(7)),
        (Key::new("tags"), tags.log_value()),
    ];
    let record = RecordBuilder::now().attributes(&fields).build();
    let snapshot = record.to_owned();

    for event in [&record, &snapshot.as_record()] {
        let nested = Value::from(event.attributes()).to_map().unwrap();
        let forwarded = RecordBuilder::now().attributes(nested).build();
        let mut iter = forwarded.attributes().iter();
        let (key, value) = iter.next_back().unwrap();
        assert_eq!(key.as_str(), "tags");
        assert_eq!(iter.len(), 1);
        assert_eq!(iter.next().unwrap().1.to_u64(), Some(7));
        assert!(iter.next_back().is_none());

        let list = value.to_list().unwrap();
        let mut items = list.iter();
        assert_eq!(items.next_back().unwrap().to_str(), Some(tag.as_str()));
        assert_eq!(items.len(), 1);
        assert_eq!(items.next().unwrap().to_static_str(), Some("http"));
        assert!(items.next_back().is_none());
    }
}

#[test]
fn display_preserves_redaction_during_debug_formatting() {
    #[derive(Debug)]
    struct Token {
        secret: &'static str,
    }

    impl fmt::Display for Token {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "[redacted {} bytes]", self.secret.len())
        }
    }

    let token = kv::display(Token { secret: "hidden" });
    assert_eq!(format!("{token:?}"), "[redacted 6 bytes]");
}

#[test]
fn formatting_adapters_preserve_text_in_context_fields_and_json() {
    let display = kv::display("hello");
    let debug = kv::debug("hello");
    assert_eq!(
        serde_json::json!([display, debug]),
        serde_json::json!(["hello", "\"hello\""])
    );

    let fields = ContextFields::new([
        ("d", ValueOwned::from(display)),
        ("b", ValueOwned::from(debug)),
    ]);
    let mut texts = Vec::new();
    fields
        .visit(&mut |_: Key, value: Value| {
            texts.push(value.to_str().unwrap().to_owned());
            Ok(())
        })
        .unwrap();
    assert_eq!(texts, ["hello", "\"hello\""]);
}

#[test]
fn integer_accessors_reject_overflow_and_lossy_coercions() {
    let min = i128::from(i64::MIN);
    let max = i128::from(i64::MAX);
    let unsigned_max = i128::from(u64::MAX);
    for n in [
        min - 1,
        min,
        -1,
        0,
        max,
        max + 1,
        unsigned_max,
        unsigned_max + 1,
    ] {
        let value = Value::i128(n);
        assert_eq!(value.to_i64(), i64::try_from(n).ok());
        assert_eq!(value.to_u64(), u64::try_from(n).ok());
        assert_eq!(value.to_u128(), u128::try_from(n).ok());
    }

    let max = i64::MAX as u128;
    let unsigned_max = u128::from(u64::MAX);
    let wide = i128::MAX as u128;
    for n in [max, max + 1, unsigned_max, unsigned_max + 1, wide, wide + 1] {
        let value = Value::u128(n);
        assert_eq!(value.to_i64(), i64::try_from(n).ok());
        assert_eq!(value.to_u64(), u64::try_from(n).ok());
        assert_eq!(value.to_i128(), i128::try_from(n).ok());
    }

    assert_eq!(Value::i64(-1).to_u64(), None);
    assert_eq!(Value::i64(-1).to_u128(), None);
    assert_eq!(Value::i64(0).to_u64(), Some(0));
    assert_eq!(Value::u64(i64::MAX as u64).to_i64(), Some(i64::MAX));
    assert_eq!(Value::u64(u64::MAX).to_i64(), None);
    assert_eq!(Value::u64(u64::MAX).to_i128(), Some(i128::from(u64::MAX)));
    assert_eq!(Value::u64(42).to_f64(), None);
    assert_eq!(Value::f64(42.0).to_i64(), None);
    assert_eq!(Value::static_str("42").to_u64(), None);
}

#[test]
fn nested_values_escape_text_and_bytes_consistently_across_snapshots() {
    let text = "λ\"s\n";
    let fields = [
        (Key::new("display"), Value::display(&text)),
        (Key::new("debug"), Value::debug(&text)),
    ];
    let bytes = Value::bytes(b"\0\nA'\"\\\x7f\xff");
    let items = [Value::none(), bytes, Value::map(&fields)];
    let list = Value::list(&items);
    let expected =
        r#"[<none>, b"\0\nA'\"\\\x7f\xff", {"display": "λ\"s\n", "debug": "\"λ\\\"s\\n\""}]"#;
    assert_eq!(list.to_string(), expected);
    assert_eq!(list.to_owned().as_value().to_string(), expected);
}

#[test]
fn duplicate_keys_preserve_insertion_order_and_resolve_get_with_last_entry_wins() {
    let k = Key::new("dup");
    let other = Key::new("other");
    let inner_entries = [
        (k, Value::i64(1)),
        (other, Value::static_str("keep")),
        (k, Value::i64(2)),
    ];
    let outer_entries = [
        (k, Value::static_str("shadowed")),
        (other, Value::u64(10)),
        (k, Value::map(&inner_entries)),
    ];

    let record = RecordBuilder::now().attributes(&outer_entries).build();

    let snapshot = record.to_owned();
    let captured = ValueOwned::try_from_serde(&record.attributes()).unwrap();
    for fields in [
        record.attributes(),
        snapshot.as_record().attributes(),
        captured.as_value().to_map().unwrap(),
    ] {
        assert_eq!(fields.iter().next().unwrap().1.to_str(), Some("shadowed"));
        let nested = fields.get("dup").unwrap().to_map().unwrap();
        let pairs: Vec<_> = nested
            .iter()
            .map(|(k, v)| (k.as_str(), v.to_i64()))
            .collect();
        assert_eq!(pairs, [("dup", Some(1)), ("other", None), ("dup", Some(2))]);
        assert_eq!(nested.get("dup").unwrap().to_i64(), Some(2));
        assert_eq!(nested.get("other").unwrap().to_str(), Some("keep"));
        assert!(nested.get("missing").is_none());
    }

    let mut visited = 0usize;
    let err = Fields::from(&outer_entries)
        .visit(&mut |_: Key, _: Value| {
            visited += 1;
            Err(Error::new("stop early"))
        })
        .unwrap_err();
    assert_eq!(visited, 1);
    assert_eq!(err.message(), "stop early");
}

#[derive(Debug)]
struct RejectDrop;

impl Filter for RejectDrop {
    fn level_hint(&self, _: Level) -> LevelHint {
        LevelHint::MayDefer
    }

    fn filter(&self, record: &Record, _: &dyn Context) -> FilterResult {
        if record.message().and_then(Message::to_static_str) == Some("drop") {
            FilterResult::Reject
        } else {
            FilterResult::Neutral
        }
    }
}

#[test]
fn inspecting_fields_and_debugging_them_leave_lazy_values_unevaluated() {
    let calls = Cell::new(0);
    let lazy = kv::lazy(|| {
        calls.set(calls.get() + 1);
        42_u64
    });
    let entries = [
        (Key::new("lazy"), lazy.log_value()),
        (Key::new("other"), Value::u64(7)),
    ];
    let fields = Fields::from(&entries);
    let _ = format!("{lazy:?} {fields:?}");
    fields.visit(&mut |_: Key, _: Value| Ok(())).unwrap();
    assert_eq!(fields.get("other").unwrap().to_u64(), Some(7));
    let (_, value) = fields.iter().next().unwrap();
    assert_eq!(calls.get(), 0);

    assert_eq!(value.to_u64(), Some(42));
    assert_eq!(calls.get(), 1);
}

#[test]
fn lazy_skips_rejected_records_and_memoizes_fields_and_messages() {
    struct CountCalls(Cell<u32>);

    impl Serialize for CountCalls {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            self.0.set(self.0.get() + 1);
            serializer.collect_map([("count", 42u64)])
        }
    }

    let sink = RecordingAppender::default();
    let logger = logforth_core::builder()
        .filter(RejectDrop)
        .append(sink.clone())
        .append(sink.clone())
        .build();
    let tree = CountCalls(Cell::new(0));
    let calls = Cell::new(0);
    let count = |text: &'static str| {
        calls.set(calls.get() + 1);
        text
    };
    let log = |message: Message<'_>| {
        let field = kv::lazy(|| count("field"));
        let serialized = kv::serde(&tree);
        let attrs = [
            (Key::new("k"), field.log_value()),
            (Key::new("tree"), serialized.log_value()),
        ];
        let record = RecordBuilder::now()
            .level(Level::Info)
            .attributes(&attrs)
            .message(message)
            .build();
        logger.log(&record);
    };
    log(Message::new("drop"));
    assert!(sink.events().is_empty());
    assert_eq!(calls.get(), 0);
    assert_eq!(tree.0.get(), 0);

    let message = kv::lazy(|| count("message"));
    log(Message::from_args(format_args!("{message}")));
    assert_eq!(sink.messages(), ["message", "message"]);
    for event in sink.events() {
        let fields = event.record.as_record().attributes();
        assert_eq!(fields.get("k").unwrap().to_str(), Some("field"));
        let map = fields.get("tree").unwrap().to_map().unwrap();
        assert_eq!(map.get("count").unwrap().to_u64(), Some(42));
    }
    assert_eq!(calls.get(), 2);
    assert_eq!(tree.0.get(), 1);
}

#[test]
fn serde_preserves_structured_variants_and_converts_map_keys_to_text() {
    #[derive(Serialize)]
    enum Event {
        Unit,
        Newtype(u32),
        Tuple(&'static str, bool),
        Struct { code: i32, retry: bool },
    }

    let events = [
        Event::Unit,
        Event::Newtype(7),
        Event::Tuple("ok", true),
        Event::Struct {
            code: 500,
            retry: false,
        },
    ];
    let payload = BTreeMap::from([(200, events)]);
    let captured = ValueOwned::try_from_serde(&payload).unwrap();
    let fields = captured.as_value().to_map().unwrap();
    assert_eq!(
        serde_json::json!(fields.get("200").unwrap()),
        serde_json::json!([
            "Unit",
            {"Newtype": 7},
            {"Tuple": ["ok", true]},
            {"Struct": {"code": 500, "retry": false}}
        ]),
    );
}

#[test]
fn serde_round_trip_preserves_bytes_and_full_width_integers() {
    #[derive(Serialize)]
    struct Payload {
        signed: i128,
        unsigned: u128,
        bytes: ValueOwned,
    }

    let payload = Payload {
        signed: i128::MIN,
        unsigned: u128::MAX,
        bytes: ValueOwned::bytes([0xde, 0xad]),
    };
    let captured = ValueOwned::try_from_serde(&payload).unwrap();
    let round_trip = ValueOwned::try_from_serde(&captured).unwrap();
    let fields = round_trip.as_value().to_map().unwrap();
    assert_eq!(fields.get("signed").unwrap().to_i128(), Some(i128::MIN));
    assert_eq!(fields.get("unsigned").unwrap().to_u128(), Some(u128::MAX));
    assert_eq!(
        fields.get("bytes").unwrap().to_bytes(),
        Some(&[0xde, 0xad][..])
    );
}

#[test]
fn serde_errors_are_returned_or_captured_as_text() {
    struct Fallible;

    impl Serialize for Fallible {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("cannot serialize secret"))
        }
    }

    let err = ValueOwned::try_from_serde(&Fallible).unwrap_err();
    assert_eq!(err.message(), "cannot serialize secret");
    let fallback = ValueOwned::from_serde(&Fallible);
    let lazy = kv::serde(Fallible);
    for value in [fallback.as_value(), lazy.as_value()] {
        assert_eq!(
            value.to_str(),
            Some("<serde error: cannot serialize secret>")
        );
    }
}

#[test]
fn debug_and_display_value_wrappers_accept_non_sync_local_formatters() {
    struct LocalCellFormatter(Cell<u32>);

    impl fmt::Debug for LocalCellFormatter {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "dbg:{}", self.0.get())
        }
    }

    impl fmt::Display for LocalCellFormatter {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "disp:{}", self.0.get())
        }
    }

    let local = LocalCellFormatter(Cell::new(7));
    let debug = Value::debug(&local);
    let display = Value::display(&local);
    let captured = [debug.to_owned(), display.to_owned()];
    let lazy_cell = LazyCell::new(|| ValueOwned::from(local.0.get()));
    let lazy = Value::lazy_owned(&lazy_cell);

    local.0.set(8);
    assert_eq!(captured[0].as_value().to_str(), Some("dbg:7"));
    assert_eq!(captured[1].as_value().to_str(), Some("disp:7"));
    assert_eq!(debug.to_debug().unwrap().log_value().to_string(), "dbg:8");
    assert_eq!(
        display.to_display().unwrap().log_value().to_string(),
        "disp:8"
    );
    assert_eq!(lazy.to_u64(), Some(8));
}
