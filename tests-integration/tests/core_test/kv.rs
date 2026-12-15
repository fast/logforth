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
use std::num::NonZeroU128;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use logforth_core::append::Filtered;
use logforth_core::context::Context;
use logforth_core::context::ContextFields;
use logforth_core::error::Error;
use logforth_core::filter::Filter;
use logforth_core::filter::FilterResult;
use logforth_core::filter::LevelFilter;
use logforth_core::filter::LevelHint;
use logforth_core::kv;
use logforth_core::kv::Key;
use logforth_core::kv::KeyOwned;
use logforth_core::kv::KeyValues;
use logforth_core::kv::LogValue;
use logforth_core::kv::Value;
use logforth_core::kv::ValueDebug;
use logforth_core::kv::ValueDisplay;
use logforth_core::kv::ValueOwned;
use logforth_core::kv::ValueView;
use logforth_core::record::Level;
use logforth_core::record::Record;
use logforth_core::record::RecordBuilder;
use serde::Serialize;
use tests_integration::RecordingAppender;

#[test]
fn keys_preserve_static_provenance_and_satisfy_borrow_str_equivalence() {
    let static_key = Key::new("service.name");
    let dynamic_raw = String::from("service.name");
    let borrowed_key = Key::borrowed(&dynamic_raw);

    assert_eq!(static_key.as_str(), "service.name");
    assert_eq!(static_key.as_ref(), "service.name");
    assert_eq!(borrowed_key.as_ref(), "service.name");
    assert_eq!(static_key, borrowed_key);
    assert_eq!(static_key.to_static_str(), Some("service.name"));
    assert_eq!(borrowed_key.to_static_str(), None);

    assert!(matches!(static_key.to_cow(), Cow::Borrowed("service.name")));
    assert!(matches!(borrowed_key.to_cow(), Cow::Owned(_)));

    let owned_from_static = KeyOwned::from("service.name");
    let owned_from_string = KeyOwned::from(dynamic_raw.clone());
    let owned_from_cow = KeyOwned::from(Cow::Borrowed("service.name"));
    let owned_from_key = KeyOwned::from(static_key);
    let owned_from_borrowed = KeyOwned::from(borrowed_key);
    assert_eq!(owned_from_static.as_str(), "service.name");
    assert_eq!(owned_from_static.as_ref(), "service.name");
    assert_eq!(owned_from_static, owned_from_string);
    assert_eq!(owned_from_static, owned_from_cow);
    assert_eq!(owned_from_static, owned_from_key);
    assert_eq!(owned_from_static, owned_from_borrowed);
    assert_eq!(
        static_key.to_owned().as_key().to_static_str(),
        Some("service.name")
    );
    assert_eq!(owned_from_borrowed.as_key().to_static_str(), None);
    assert_eq!(
        owned_from_static.as_key().to_static_str(),
        Some("service.name")
    );
    assert_eq!(owned_from_string.as_key().to_static_str(), None);

    assert!(matches!(
        Cow::from(owned_from_static),
        Cow::Borrowed("service.name")
    ));
    assert!(matches!(Cow::from(owned_from_borrowed), Cow::Owned(s) if s == dynamic_raw));
    assert_eq!(String::from(owned_from_key), dynamic_raw);

    let mut hash_map = HashMap::new();
    hash_map.insert(static_key, 1);
    assert_eq!(hash_map.get("service.name"), Some(&1));
    assert_eq!(hash_map.get(&borrowed_key), Some(&1));

    let mut btree_map = BTreeMap::new();
    btree_map.insert(owned_from_string, 2);
    assert_eq!(btree_map.get("service.name"), Some(&2));
}

#[test]
fn log_value_and_value_owned_project_scalars_containers_and_wrappers() {
    let wide = NonZeroU128::new(u128::MAX).unwrap();
    assert_eq!(wide.log_value().to_u128(), Some(u128::MAX));
    assert_eq!(ValueOwned::from(wide).as_value().to_u128(), Some(u128::MAX));

    let text = String::from("wrapped");
    let rc: Rc<str> = Rc::from(text.as_str());
    let arc: Arc<str> = Arc::from(text.as_str());
    let cow: Cow<'_, str> = Cow::Borrowed(&text);
    let wrappers: [&dyn LogValue; 4] = [&&text, &rc, &arc, &cow];
    for wrapper in wrappers {
        assert_eq!(wrapper.log_value().to_str(), Some(text.as_str()));
    }

    assert_eq!(None::<u64>.log_value().to_string(), "<none>");
    let box_bytes: Box<[u8]> = Box::from(&b"\x00\r\n\t\\\"A\x7f"[..]);
    let bytes_view = box_bytes.log_value();
    assert_eq!(bytes_view.to_bytes(), Some(&b"\x00\r\n\t\\\"A\x7f"[..]));
    assert_eq!(bytes_view.to_string(), "b\"\\0\\r\\n\\t\\\\\\\"A\\x7f\"");

    let owned_list = ValueOwned::list([
        ValueOwned::from(Value::i64(1)),
        ValueOwned::from(Value::static_str("two")),
    ]);
    let borrowed_owned = Value::owned(&owned_list).to_owned();
    let list_view = borrowed_owned.log_value().to_list().unwrap();
    assert_eq!(list_view.len(), 2);
    let items: Vec<_> = list_view.into_iter().collect();
    assert_eq!(items[0].to_i64(), Some(1));
    assert_eq!(items[1].to_static_str(), Some("two"));
}

#[test]
fn string_views_preserve_provenance_through_snapshots_and_lazy_values() {
    let text = String::from("text");
    for (direct, expected) in [
        (Value::static_str("text"), Some("text")),
        (Value::str(&text), None),
    ] {
        let owned = direct.to_owned();
        let lazy = kv::lazy(|| direct.to_owned());
        for value in [direct, owned.as_value(), lazy.as_value()] {
            assert!(matches!(value.view(), ValueView::Str("text")));
            assert_eq!(value.to_static_str(), expected);
            let cow = value.to_cow().unwrap();
            assert_eq!(cow, text);
            assert_eq!(matches!(cow, Cow::Borrowed(_)), expected.is_some());
        }
    }
}

#[test]
fn container_views_forward_both_backings_in_reverse_order() {
    let values = [Value::i64(1), Value::i64(2)];
    let owned = values.map(|v| v.to_owned());
    for value in [Value::list(&values), owned.as_slice().log_value()] {
        let list = value.to_list().unwrap();
        for forwarded in [Value::from(list), list.log_value()] {
            let mut iter = forwarded.to_list().unwrap().iter().rev();
            assert_eq!(iter.next().unwrap().to_i64(), Some(2));
            assert_eq!(iter.len(), 1);
            assert_eq!(iter.next().unwrap().to_i64(), Some(1));
        }
    }

    let pairs = [(Key::new("a"), values[0]), (Key::new("b"), values[1])];
    let owned = pairs.map(|(k, v)| (k.to_owned(), v.to_owned()));
    let owned_map = owned.as_slice().log_value().to_map().unwrap();
    assert_eq!(owned_map.get("b").unwrap().to_i64(), Some(2));
    for kvs in [KeyValues::from(&pairs), KeyValues::from(&owned)] {
        let keys: Vec<_> = kvs.iter().rev().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["b", "a"]);
        let map = Value::from(kvs).to_map().unwrap();
        for forwarded in [Value::from(map), map.log_value(), kvs.log_value()] {
            let map = forwarded.to_map().unwrap();
            let entries: Vec<_> = map
                .iter()
                .rev()
                .map(|(k, v)| (k.as_str(), v.to_i64()))
                .collect();
            assert_eq!(entries, [("b", Some(2)), ("a", Some(1))]);
        }
    }
}

#[test]
fn record_borrows_pairs_with_independent_key_and_value_lifetimes() {
    fn build<'a, 'k: 'a, 'v: 'a>(pairs: &'a [(Key<'k>, Value<'v>)]) -> Record<'a> {
        RecordBuilder::now().key_values(pairs).build()
    }

    let text = String::from("ready");
    let pairs = [(Key::new("status"), Value::str(&text))];
    assert_eq!(
        build(&pairs).key_values().get("status").unwrap().to_str(),
        Some(text.as_str())
    );
}

#[test]
fn debug_and_display_map_optional_references() {
    let some = Some(String::from("hello"));
    let debug = some.as_ref().map(kv::debug);
    let display = some.as_ref().map(kv::display);
    assert!(debug.log_value().to_debug().is_some());
    assert!(display.log_value().to_display().is_some());
    assert_eq!(debug.unwrap().to_string(), r#""hello""#);
    assert_eq!(display.unwrap().to_string(), "hello");

    let none = None::<String>;
    let debug = none.as_ref().map(kv::debug);
    let display = none.as_ref().map(kv::display);
    assert!(debug.log_value().is_none());
    assert!(display.log_value().is_none());

    let path = Path::new("/tmp/logforth.log");
    let direct = kv::display(path.display());
    let mapped = Some(path).map(|p| kv::display(p.display()));
    assert_eq!(direct.to_string(), "/tmp/logforth.log");
    assert_eq!(mapped.log_value().to_string(), "/tmp/logforth.log");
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

    struct DisplayOnly;

    impl fmt::Display for DisplayOnly {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("public")
        }
    }

    let token = Some(kv::display(Token { secret: "hidden" }));
    assert_eq!(format!("{token:?}"), "Some([redacted 6 bytes])");
    assert_eq!(format!("{:?}", kv::display(DisplayOnly)), "public");
}

#[test]
fn formatting_adapters_preserve_text_in_context_fields_and_json() {
    let display = kv::display("hello");
    let debug = kv::debug("hello");
    assert_eq!(format!("{debug:?}"), r#""hello""#);
    assert_eq!(serde_json::to_string(&display).unwrap(), r#""hello""#);
    assert_eq!(serde_json::to_string(&debug).unwrap(), r#""\"hello\"""#);

    let fields = ContextFields::new([
        ("d", ValueOwned::from(display)),
        ("b", ValueOwned::from(debug)),
    ]);
    let mut expected = [("d", "hello"), ("b", r#""hello""#)].into_iter();
    fields
        .visit(&mut |key: Key, value: Value| {
            let (name, text) = expected.next().unwrap();
            assert_eq!(key.as_ref(), name);
            assert_eq!(value.to_str(), Some(text));
            Ok(())
        })
        .unwrap();
    assert_eq!(expected.next(), None);
}

#[test]
fn value_integer_accessors_convert_losslessly_and_reject_out_of_range_values() {
    assert!(Value::none().is_none());
    assert_eq!(Value::i64(8080).to_u64(), Some(8080));
    assert_eq!(Value::u64(8080).to_i64(), Some(8080));
    assert_eq!(Value::i64(8080).to_u128(), Some(8080));
    assert_eq!(Value::u128(8080).to_i128(), Some(8080));

    fn assert_integer_accessors(
        value: Value<'_>,
        expected: (Option<i64>, Option<u64>, Option<i128>, Option<u128>),
    ) {
        let actual = (
            value.to_i64(),
            value.to_u64(),
            value.to_i128(),
            value.to_u128(),
        );
        assert_eq!(actual, expected, "mismatch for {value}");
    }

    for n in [i64::MIN, -1, 0, i64::MAX] {
        let unsigned = u64::try_from(n).ok();
        let expected = (Some(n), unsigned, Some(n.into()), unsigned.map(u128::from));
        assert_integer_accessors(Value::i64(n), expected);
    }
    for n in [i64::MAX as u64, i64::MAX as u64 + 1, u64::MAX] {
        let expected = (n.try_into().ok(), Some(n), Some(n.into()), Some(n.into()));
        assert_integer_accessors(Value::u64(n), expected);
    }
    for n in [
        i128::MIN,
        i128::from(i64::MIN) - 1,
        i128::from(i64::MIN),
        i128::from(i64::MAX),
        i128::from(i64::MAX) + 1,
        i128::from(u64::MAX),
        i128::from(u64::MAX) + 1,
        i128::MAX,
    ] {
        let signed64 = i64::try_from(n).ok();
        let unsigned64 = u64::try_from(n).ok();
        let expected = (signed64, unsigned64, Some(n), n.try_into().ok());
        assert_integer_accessors(Value::i128(n), expected);
    }
    for n in [
        i64::MAX as u128,
        i64::MAX as u128 + 1,
        u128::from(u64::MAX),
        u128::from(u64::MAX) + 1,
        i128::MAX as u128,
        i128::MAX as u128 + 1,
        u128::MAX,
    ] {
        let signed64 = i64::try_from(n).ok();
        let unsigned64 = u64::try_from(n).ok();
        let expected = (signed64, unsigned64, n.try_into().ok(), Some(n));
        assert_integer_accessors(Value::u128(n), expected);
    }
    for value in [
        Value::f64(42.0),
        Value::static_str("42"),
        Value::bool(true),
        Value::none(),
    ] {
        assert_integer_accessors(value, (None, None, None, None));
    }

    // `to_f64` remains strictly `ValueView::F64` without lossy integer coercion.
    assert_eq!(Value::i64(42).to_f64(), None);
    assert_eq!(Value::u64(42).to_f64(), None);
}

#[test]
fn container_display_formats_values_consistently_across_sync_and_owned_paths() {
    let dynamic_str = String::from("borrowed");
    let dynamic_key = String::from("dyn_key");
    let formatted = "λ's \"line\"\n";
    let inner_map = [
        (Key::new("ok"), Value::bool(true)),
        (Key::borrowed(&dynamic_key), Value::u64(7)),
        (Key::new("display"), Value::display(&formatted)),
        (Key::new("debug"), Value::debug(&formatted)),
    ];
    let list_items = [
        Value::i64(-1),
        Value::str(&dynamic_str),
        Value::static_str("static"),
        Value::char('x'),
        Value::none(),
        Value::bytes(b"\x00\nA"),
        Value::display(&formatted),
        Value::debug(&formatted),
        Value::map(&inner_map),
    ];
    let top_kvs = [
        (Key::new("items"), Value::list(&list_items)),
        (Key::new("meta"), Value::map(&inner_map)),
    ];

    let expected_display = r#""λ's \"line\"\n""#;
    let expected_debug = r#""\"λ's \\\"line\\\"\\n\"""#;
    let expected_map = format!(
        r#"{{"ok": true, "dyn_key": 7, "display": {expected_display}, "debug": {expected_debug}}}"#
    );
    let expected_list = format!(
        r#"[-1, "borrowed", "static", 'x', <none>, b"\0\nA", {expected_display}, {expected_debug}, {expected_map}]"#
    );

    let record = RecordBuilder::now().key_values(top_kvs.as_slice()).build();
    let verify = |r: &Record<'_>| {
        let mut iter = r.key_values().iter();
        let (_, first_val) = iter.next().unwrap();
        assert_eq!(first_val.to_string(), expected_list);

        let (_, second_val) = iter.clone().next().unwrap();
        assert_eq!(second_val.to_string(), expected_map);
    };

    verify(&record);
    record.to_owned().with(|owned_record| verify(&owned_record));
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

    let record = RecordBuilder::now()
        .key_values(outer_entries.as_slice())
        .build();

    let verify = |r: &Record<'_>| {
        let kvs = r.key_values();
        assert_eq!(kvs.len(), 3);
        assert!(!kvs.is_empty());

        let visited_keys: Vec<_> = kvs
            .into_iter()
            .map(|(key, _)| key.as_str().to_owned())
            .collect();
        assert_eq!(visited_keys, ["dup", "other", "dup"]);

        let inner_map = kvs.get("dup").unwrap().to_map().unwrap();
        assert_eq!(inner_map.len(), 3);
        let inner_keys: Vec<_> = (&inner_map).into_iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(inner_keys, ["dup", "other", "dup"]);
        assert_eq!(inner_map.get("dup").unwrap().to_i64(), Some(2));
        assert_eq!(inner_map.get("other").unwrap().to_str(), Some("keep"));
        assert!(inner_map.get("missing").is_none());
        assert!(kvs.get("missing").is_none());
    };

    verify(&record);
    record.to_owned().with(|owned_record| verify(&owned_record));

    // Visitor errors stop iteration immediately.
    let mut visited = 0usize;
    let err = KeyValues::from(outer_entries.as_slice())
        .visit(&mut |_: Key, _: Value| {
            visited += 1;
            Err(Error::new("stop early"))
        })
        .unwrap_err();
    assert_eq!(visited, 1);
    assert_eq!(err.message(), "stop early");
}

#[derive(Serialize)]
struct UnitMarker;

#[derive(Serialize)]
struct NewtypeId(u64);

#[derive(Serialize)]
enum EventShape {
    Unit,
    Newtype(u32),
    Tuple(&'static str, bool),
    Struct { code: i32, retry: bool },
}

#[derive(Serialize)]
struct ComplexPayload {
    unit: (),
    marker: UnitMarker,
    id: NewtypeId,
    big_signed: i128,
    big_unsigned: u128,
    bytes: StatusBytes,
    variants: Vec<EventShape>,
    numeric_map: BTreeMap<u32, &'static str>,
}

struct StatusBytes;

impl Serialize for StatusBytes {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(b"\xde\xad")
    }
}

struct FallibleSerialize;

#[derive(Debug)]
struct RejectDrop;

impl Filter for RejectDrop {
    fn level_hint(&self, _: Level) -> LevelHint {
        LevelHint::MayDefer
    }

    fn filter(&self, record: &Record, _: &dyn Context) -> FilterResult {
        if record.message_static() == Some("drop") {
            FilterResult::Reject
        } else {
            FilterResult::Neutral
        }
    }
}

#[test]
fn iter_visit_and_get_do_not_force_unrelated_lazy_values() {
    let calls = AtomicUsize::new(0);
    let lazy = kv::lazy(|| {
        calls.fetch_add(1, Ordering::Relaxed);
        42_u64
    });
    let entries = [
        (Key::new("other"), Value::u64(7)),
        (Key::new("lazy"), lazy.log_value()),
    ];
    let fields = KeyValues::from(entries.as_slice());

    assert!(
        fields
            .iter()
            .map(|(key, _)| key.as_str())
            .eq(["other", "lazy"])
    );
    fields.visit(&mut |_: Key, _: Value| Ok(())).unwrap();
    assert_eq!(fields.get("other").unwrap().to_u64(), Some(7));
    let value = fields.get("lazy").unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 0);

    assert_eq!(value.to_u64(), Some(42));
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[test]
fn lazy_skips_rejected_records_and_memoizes_fields_and_messages() {
    struct CountCalls(AtomicUsize);

    impl Serialize for CountCalls {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            self.0.fetch_add(1, Ordering::Relaxed);
            serializer.collect_map([("count", 42u64)])
        }
    }

    let sink = RecordingAppender::default();
    let logger = logforth_core::builder()
        .append(Filtered::new(sink.clone()).filter(LevelFilter::Equal(Level::Warn)))
        .append(
            Filtered::new(sink.clone())
                .filter(LevelFilter::MoreSevereEqual(Level::Info))
                .filter(RejectDrop),
        )
        .build();

    let calls = AtomicUsize::new(0);
    let serde_calls = CountCalls(AtomicUsize::new(0));
    let count = || calls.fetch_add(1, Ordering::Relaxed);
    assert!(!logger.level_mask().contains(Level::Debug));
    logforth_core::debug!(logger, ["k" = kv::lazy(count)], "{}", kv::lazy(count));
    assert_eq!(calls.load(Ordering::Relaxed), 0);

    assert!(logger.level_mask().contains(Level::Info));
    logforth_core::info!(
        logger,
        ["k" = kv::lazy(count), "tree" = kv::serde(&serde_calls)],
        "drop"
    );
    assert!(sink.events().is_empty());
    assert_eq!(calls.load(Ordering::Relaxed), 0);
    assert_eq!(serde_calls.0.load(Ordering::Relaxed), 0);

    let message_calls = AtomicUsize::new(0);
    logforth_core::warn!(
        logger,
        ["k" = kv::lazy(count), "tree" = kv::serde(&serde_calls)],
        "{}",
        kv::lazy(|| message_calls.fetch_add(1, Ordering::Relaxed))
    );
    let events = sink.events();
    assert_eq!(events.len(), 2);
    for event in events {
        event.record.with(|record| {
            assert_eq!(record.key_values().get("k").unwrap().to_u64(), Some(0));
            let tree = record.key_values().get("tree").unwrap().to_map().unwrap();
            assert_eq!(tree.get("count").unwrap().to_u64(), Some(42));
            assert_eq!(record.message().unwrap().to_string(), "0");
        });
    }
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(message_calls.load(Ordering::Relaxed), 1);
    assert_eq!(serde_calls.0.load(Ordering::Relaxed), 1);
    assert_eq!(
        kv::serde("unsized str").as_value().to_str(),
        Some("unsized str")
    );
}

#[test]
fn lazy_debug_observes_cached_state_with_a_non_send_initializer() {
    let calls = Cell::new(0);
    let label: Rc<str> = Rc::from("ready");
    let value = kv::lazy(|| {
        calls.set(calls.get() + 1);
        label.to_string()
    });
    let _ = format!("{value:?}");
    let _ = format!("{:?}", value.log_value());
    let entries = [(Key::new("k"), value.log_value())];
    let _ = format!("{:?}", KeyValues::from(entries.as_slice()));
    assert_eq!(calls.get(), 0);
    assert_eq!(value.to_string(), "ready");
    assert_eq!(value.as_value().to_str(), Some("ready"));
    assert_eq!(calls.get(), 1);
}

impl Serialize for FallibleSerialize {
    fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
        Err(serde::ser::Error::custom("cannot serialize secret"))
    }
}

#[test]
fn serde_captures_structured_trees_and_degrades_gracefully_on_failure() {
    let owned = kv::serde(vec![1_u64, 2]);
    let values = Some(vec![1_u64, 2]);
    let borrowed = values.as_ref().map(kv::serde);
    for field in [owned.log_value(), borrowed.log_value()] {
        let list = field.to_list().unwrap();
        assert!(list.iter().map(|v| v.to_u64()).eq([Some(1), Some(2)]));
    }

    let payload = ComplexPayload {
        unit: (),
        marker: UnitMarker,
        id: NewtypeId(42),
        big_signed: i128::MIN,
        big_unsigned: u128::MAX,
        bytes: StatusBytes,
        variants: vec![
            EventShape::Unit,
            EventShape::Newtype(7),
            EventShape::Tuple("ok", true),
            EventShape::Struct {
                code: 500,
                retry: false,
            },
        ],
        numeric_map: BTreeMap::from([(200, "ok")]),
    };

    let owned = ValueOwned::try_from_serde(&payload).unwrap();
    let root = owned.as_value().to_map().unwrap();

    assert!(root.get("unit").unwrap().is_none());
    assert_eq!(
        root.get("marker").unwrap().to_static_str(),
        Some("UnitMarker")
    );
    assert_eq!(root.get("id").unwrap().to_u64(), Some(42));
    assert_eq!(root.get("big_signed").unwrap().to_i128(), Some(i128::MIN));
    assert_eq!(root.get("big_unsigned").unwrap().to_u128(), Some(u128::MAX));
    assert_eq!(
        root.get("bytes").unwrap().to_bytes(),
        Some(&b"\xde\xad"[..])
    );

    let variants: Vec<_> = root
        .get("variants")
        .unwrap()
        .to_list()
        .unwrap()
        .iter()
        .collect();
    assert_eq!(variants[0].to_static_str(), Some("Unit"));
    assert_eq!(
        variants[1]
            .to_map()
            .unwrap()
            .get("Newtype")
            .unwrap()
            .to_u64(),
        Some(7)
    );
    let tuple_items: Vec<_> = variants[2]
        .to_map()
        .unwrap()
        .get("Tuple")
        .unwrap()
        .to_list()
        .unwrap()
        .iter()
        .collect();
    assert_eq!(tuple_items[0].to_str(), Some("ok"));
    assert_eq!(tuple_items[1].to_bool(), Some(true));
    let struct_variant = variants[3]
        .to_map()
        .unwrap()
        .get("Struct")
        .unwrap()
        .to_map()
        .unwrap();
    assert_eq!(struct_variant.get("code").unwrap().to_i64(), Some(500));
    assert_eq!(struct_variant.get("retry").unwrap().to_bool(), Some(false));

    let numeric_map = root.get("numeric_map").unwrap().to_map().unwrap();
    assert_eq!(numeric_map.get("200").unwrap().to_str(), Some("ok"));

    // Round-trip `ValueOwned`, `KeyValues`, `ValueDebug`, and `ValueDisplay` through `Serialize`.
    let reserialized = ValueOwned::try_from_serde(&owned).unwrap();
    assert_eq!(
        reserialized
            .as_value()
            .to_map()
            .unwrap()
            .get("big_unsigned")
            .unwrap()
            .to_u128(),
        Some(u128::MAX)
    );
    let fmt_entries = [
        (Key::new("dbg"), Value::debug(&42_u32)),
        (Key::new("disp"), Value::display(&"plain")),
    ];
    let serialized_kvs =
        ValueOwned::try_from_serde(&KeyValues::from(fmt_entries.as_slice())).unwrap();
    let kvs_map = serialized_kvs.as_value().to_map().unwrap();
    assert_eq!(kvs_map.get("dbg").unwrap().to_str(), Some("42"));
    assert_eq!(kvs_map.get("disp").unwrap().to_str(), Some("plain"));
    assert_eq!(
        ValueOwned::try_from_serde(&ValueDebug::new(&7_u8))
            .unwrap()
            .as_value()
            .to_str(),
        Some("7")
    );
    assert_eq!(
        ValueOwned::from_serde(&ValueDisplay::new(&"ok"))
            .as_value()
            .to_str(),
        Some("ok")
    );

    // Fallible `Serialize` implementations return `Err` or a non-panicking placeholder string.
    let err = ValueOwned::try_from_serde(&FallibleSerialize).unwrap_err();
    assert_eq!(err.message(), "cannot serialize secret");
    let fallback = ValueOwned::from_serde(&FallibleSerialize);
    assert_eq!(
        fallback.as_value().to_str(),
        Some("<serde error: cannot serialize secret>")
    );
    assert_eq!(
        kv::serde(FallibleSerialize).as_value().to_str(),
        Some("<serde error: cannot serialize secret>")
    );
    assert_eq!(
        ValueOwned::from_serde(&kv::lazy(|| 42_u64))
            .as_value()
            .to_u64(),
        Some(42)
    );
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
    assert_eq!(debug.to_owned().as_value().to_str(), Some("dbg:7"));
    assert_eq!(display.to_owned().as_value().to_str(), Some("disp:7"));

    let lazy_cell = LazyCell::new(|| ValueOwned::from(local.0.get()));
    let lazy = Value::lazy_owned(&lazy_cell);

    local.0.set(8);
    assert_eq!(debug.to_string(), "dbg:8");
    assert_eq!(display.to_string(), "disp:8");
    assert_eq!(debug.to_debug().unwrap().log_value().to_string(), "dbg:8");
    assert_eq!(
        display.to_display().unwrap().log_value().to_string(),
        "disp:8"
    );
    assert_eq!(kv::debug(&local).log_value().to_string(), "dbg:8");
    assert_eq!(kv::display(&local).log_value().to_string(), "disp:8");
    assert_eq!(lazy.to_u64(), Some(8));
}
