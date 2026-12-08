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
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::num::NonZeroI16;
use std::num::NonZeroI128;
use std::num::NonZeroU32;
use std::num::NonZeroU128;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

use logforth::kv;
use logforth_core::diagnostic::Diagnostic;
use logforth_core::error::Error;
use logforth_core::filter::Filter;
use logforth_core::filter::FilterResult;
use logforth_core::filter::LevelFilter;
use logforth_core::kv::DebugValue;
use logforth_core::kv::DisplayValue;
use logforth_core::kv::Key;
use logforth_core::kv::KeyOwned;
use logforth_core::kv::KeyValues;
use logforth_core::kv::KeyView;
use logforth_core::kv::LogValue;
use logforth_core::kv::Value;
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
    assert_eq!(borrowed_key.view().as_ref(), "service.name");
    assert_eq!(static_key, borrowed_key);
    assert_eq!(static_key.view(), borrowed_key.view());
    assert_eq!(static_key.view().to_static_str(), Some("service.name"));
    assert_eq!(borrowed_key.view().to_static_str(), None);

    assert!(matches!(
        static_key.view().to_cow(),
        Cow::Borrowed("service.name")
    ));
    assert!(matches!(borrowed_key.view().to_cow(), Cow::Owned(_)));

    let owned_from_static = KeyOwned::from("service.name");
    let owned_from_string = KeyOwned::from(dynamic_raw.clone());
    let owned_from_cow = KeyOwned::from(Cow::Borrowed("service.name"));
    let owned_from_key = KeyOwned::from(static_key);
    let owned_from_view = KeyOwned::from(borrowed_key.view());
    assert_eq!(owned_from_static.as_str(), "service.name");
    assert_eq!(owned_from_static.as_ref(), "service.name");
    assert_eq!(owned_from_static, owned_from_string);
    assert_eq!(owned_from_static, owned_from_cow);
    assert_eq!(owned_from_static, owned_from_key);
    assert_eq!(owned_from_static, owned_from_view);
    assert_eq!(
        static_key.to_owned().view().to_static_str(),
        Some("service.name")
    );
    assert_eq!(owned_from_view.view().to_static_str(), None);
    assert_eq!(
        owned_from_static.view().to_static_str(),
        Some("service.name")
    );
    assert_eq!(owned_from_string.view().to_static_str(), None);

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
    let nz_i16 = NonZeroI16::new(-12).unwrap();
    let nz_u32 = NonZeroU32::new(8080).unwrap();
    let nz_i128 = NonZeroI128::new(i128::MIN + 1).unwrap();
    let nz_u128 = NonZeroU128::new(u128::MAX).unwrap();

    assert_eq!(true.log_value().view().to_bool(), Some(true));
    assert_eq!('λ'.log_value().view().to_char(), Some('λ'));
    assert_eq!((-7_i8).log_value().view().to_i64(), Some(-7));
    assert_eq!((-8_isize).log_value().view().to_i64(), Some(-8));
    assert_eq!(42_u16.log_value().view().to_u64(), Some(42));
    assert_eq!(99_usize.log_value().view().to_u64(), Some(99));
    assert_eq!(1.5_f32.log_value().view().to_f64(), Some(1.5));
    assert_eq!(nz_i16.log_value().view().to_i64(), Some(-12));
    assert_eq!(nz_u32.log_value().view().to_u64(), Some(8080));
    assert_eq!(nz_i128.log_value().view().to_i128(), Some(i128::MIN + 1));
    assert_eq!(nz_u128.log_value().view().to_u128(), Some(u128::MAX));

    // Smart pointers, Cow, and Option delegate through `LogValue`.
    let rc_str: Rc<str> = Rc::from("rc");
    let arc_str: Arc<str> = Arc::from("arc");
    let box_bytes: Box<[u8]> = Box::from(&b"\x00\r\n\t\\\"A\x7f"[..]);
    let cow_str: Cow<'_, str> = Cow::Owned(String::from("cow"));

    assert_eq!(rc_str.log_value().view().to_str(), Some("rc"));
    assert_eq!(arc_str.log_value().view().to_str(), Some("arc"));
    assert_eq!(cow_str.log_value().view().to_str(), Some("cow"));
    assert!(None::<u64>.log_value().view().is_none());
    assert!(!Some(0_u64).log_value().view().is_none());
    assert!(!"".log_value().view().is_none());
    assert_eq!(None::<u64>.log_value().view().to_string(), "<none>");

    let bytes_view = box_bytes.log_value();
    assert_eq!(
        bytes_view.view().to_bytes(),
        Some(&b"\x00\r\n\t\\\"A\x7f"[..])
    );
    assert_eq!(
        bytes_view.view().to_string(),
        "b\"\\0\\r\\n\\t\\\\\\\"A\\x7f\""
    );

    // ValueOwned From conversions and container round-trips.
    let owned_none: ValueOwned = Option::<i32>::None.into();
    assert!(owned_none.view().is_none());
    assert_eq!(ValueOwned::from(nz_i16).view().to_i64(), Some(-12));
    assert_eq!(ValueOwned::from(nz_u32).view().to_u64(), Some(8080));
    assert_eq!(
        ValueOwned::from(nz_i128).view().to_i128(),
        Some(i128::MIN + 1)
    );
    assert_eq!(ValueOwned::from(nz_u128).view().to_u128(), Some(u128::MAX));

    let owned_list = ValueOwned::list([
        ValueOwned::from(Value::i64(1)),
        ValueOwned::from(Value::static_str("two").view()),
    ]);
    let borrowed_owned = Value::owned(&owned_list).to_owned();
    let list_view = borrowed_owned.log_value().view().to_list().unwrap();
    assert_eq!(list_view.len(), 2);
    assert!(!list_view.is_empty());
    let items: Vec<_> = list_view.into_iter().collect();
    assert_eq!(items[0].to_i64(), Some(1));
    assert_eq!(items[1].to_static_str(), Some("two"));
}

#[test]
fn value_view_integer_accessors_convert_losslessly_and_reject_out_of_range_values() {
    const {
        assert!(ValueView::None.is_none());
        assert!(matches!(ValueView::I64(8080).to_u64(), Some(8080)));
        assert!(matches!(ValueView::U64(8080).to_i64(), Some(8080)));
        assert!(matches!(ValueView::I64(8080).to_u128(), Some(8080)));
        assert!(matches!(ValueView::U128(8080).to_i128(), Some(8080)));
    }

    fn assert_int_view(
        view: ValueView<'_>,
        expected: (Option<i64>, Option<u64>, Option<i128>, Option<u128>),
    ) {
        let actual = (view.to_i64(), view.to_u64(), view.to_i128(), view.to_u128());
        assert_eq!(actual, expected, "mismatch for view {view}");
    }

    for n in [i64::MIN, -1, 0, i64::MAX] {
        let unsigned = u64::try_from(n).ok();
        let expected = (Some(n), unsigned, Some(n.into()), unsigned.map(u128::from));
        assert_int_view(ValueView::I64(n), expected);
    }
    for n in [i64::MAX as u64, i64::MAX as u64 + 1, u64::MAX] {
        let expected = (n.try_into().ok(), Some(n), Some(n.into()), Some(n.into()));
        assert_int_view(ValueView::U64(n), expected);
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
        assert_int_view(ValueView::I128(n), expected);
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
        assert_int_view(ValueView::U128(n), expected);
    }
    for view in [
        ValueView::F64(42.0),
        ValueView::StaticStr("42"),
        ValueView::Bool(true),
        ValueView::None,
    ] {
        assert_int_view(view, (None, None, None, None));
    }

    // `to_f64` remains strictly `ValueView::F64` without lossy integer coercion.
    assert_eq!(ValueView::I64(42).to_f64(), None);
    assert_eq!(ValueView::U64(42).to_f64(), None);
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

    let record = RecordBuilder::new().key_values(top_kvs.as_slice()).build();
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
fn key_values_accept_vector_references_and_boxed_strings() {
    let label = String::from("active");
    let borrowed = vec![(Key::new("state"), Value::str(&label))];
    let owned = vec![(
        KeyOwned::from(Box::<str>::from("state")),
        ValueOwned::from(Box::<str>::from("active")),
    )];
    let record = RecordBuilder::new().key_values(&owned).build();

    for kvs in [
        KeyValues::from(&borrowed),
        KeyValues::from(&owned),
        record.key_values(),
    ] {
        assert_eq!(kvs.get("state").unwrap().to_str(), Some("active"));
    }
}

#[test]
fn key_values_default_to_empty_and_accept_array_references() {
    assert!(KeyValues::default().is_empty());

    let borrowed = [(Key::new("a"), Value::i64(1))];
    let owned = [(KeyOwned::new("b"), ValueOwned::str("ok"))];
    let borrowed_kvs = KeyValues::from(&borrowed);
    let owned_kvs = KeyValues::from(&owned);
    assert_eq!(borrowed_kvs.get("a").unwrap().to_i64(), Some(1));
    assert_eq!(owned_kvs.get("b").unwrap().to_str(), Some("ok"));

    let record = RecordBuilder::new().key_values(&borrowed).build();
    assert_eq!(record.key_values().get("a").unwrap().to_i64(), Some(1));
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

    let record = RecordBuilder::new()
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
        .visit(&mut |_: KeyView, _: ValueView| {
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
    fn filter_level(&self, _: Level) -> FilterResult {
        FilterResult::Neutral
    }

    fn filter(&self, record: &Record, _: &dyn Diagnostic) -> FilterResult {
        if record.payload().as_str() == Some("drop") {
            FilterResult::Reject
        } else {
            FilterResult::Neutral
        }
    }
}

#[test]
fn lazy_skips_rejected_records_and_memoizes_fields_and_payloads() {
    let sink = RecordingAppender::default();
    let logger = logforth_core::builder()
        .dispatch(|d| {
            d.filter(LevelFilter::Equal(Level::Warn))
                .append(sink.clone())
        })
        .dispatch(|d| {
            d.filter(LevelFilter::MoreSevereEqual(Level::Info))
                .filter(RejectDrop)
                .append(sink.clone())
        })
        .build();

    let calls = AtomicUsize::new(0);
    let count = || calls.fetch_add(1, Ordering::Relaxed);
    assert!(!logger.enabled(Level::Debug));
    logforth_core::debug!(logger, ["k" = kv::lazy(count)], "{}", kv::lazy(count));
    assert_eq!(calls.load(Ordering::Relaxed), 0);

    assert!(logger.enabled(Level::Info));
    logforth_core::info!(logger, ["k" = kv::lazy(count)], "drop");
    assert!(sink.events().is_empty());
    assert_eq!(calls.load(Ordering::Relaxed), 0);

    let payload_calls = AtomicUsize::new(0);
    logforth_core::warn!(
        logger,
        ["k" = kv::lazy(count)],
        "{}",
        kv::lazy(|| payload_calls.fetch_add(1, Ordering::Relaxed))
    );
    let events = sink.events();
    assert_eq!(events.len(), 2);
    for event in events {
        event.record.with(|record| {
            assert_eq!(record.key_values().get("k").unwrap().to_u64(), Some(0));
            assert_eq!(record.payload().to_string(), "0");
        });
    }
    assert_eq!(calls.load(Ordering::Relaxed), 1);
    assert_eq!(payload_calls.load(Ordering::Relaxed), 1);
}

#[test]
fn lazy_debug_observes_cached_state_with_a_non_send_initializer() {
    let calls = std::cell::Cell::new(0);
    let label: Rc<str> = Rc::from("ready");
    let value = kv::lazy(|| {
        calls.set(calls.get() + 1);
        label.to_string()
    });
    let _ = format!("{value:?}");
    assert_eq!(calls.get(), 0);
    assert_eq!(value.to_string(), "ready");
    assert_eq!(value.view().to_str(), Some("ready"));
    assert_eq!(calls.get(), 1);
}

#[test]
fn static_lazy_value_formats_and_preserves_field_type() {
    static VALUE: kv::ValueLazy = kv::ValueLazy::new(|| ValueOwned::from(42_u64));

    let sink = RecordingAppender::default();
    let logger = logforth_core::builder()
        .dispatch(|d| d.append(sink.clone()))
        .build();
    assert_eq!(ValueOwned::from_serde(&VALUE).view().to_u64(), Some(42));
    logforth_core::info!(logger, ["k" = VALUE], "{}", VALUE);
    sink.events()[0].record.with(|record| {
        assert_eq!(record.key_values().get("k").unwrap().to_u64(), Some(42));
        assert_eq!(record.payload().to_string(), "42");
    });
}

#[test]
fn lazy_panic_poisons_subsequent_reads() {
    let calls = AtomicUsize::new(0);
    let value = kv::ValueLazy::new(|| {
        calls.fetch_add(1, Ordering::Relaxed);
        panic!("initialization failed");
    });
    for _ in 0..2 {
        assert!(std::panic::catch_unwind(|| &*value).is_err());
    }
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[test]
fn lazy_concurrent_readers_share_one_snapshot() {
    let calls = AtomicUsize::new(0);
    let value = kv::lazy(|| calls.fetch_add(1, Ordering::Relaxed));
    let start = std::sync::Barrier::new(2);
    let read = || {
        start.wait();
        &*value
    };
    std::thread::scope(|scope| {
        let other = scope.spawn(read);
        assert!(std::ptr::eq(read(), other.join().unwrap()));
    });
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[test]
fn lazy_serde_skips_rejected_records_and_memoizes_across_dispatches() {
    struct CountCalls(AtomicUsize);

    impl Serialize for CountCalls {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            self.0.fetch_add(1, Ordering::Relaxed);
            serializer.collect_map([("count", 42u64)])
        }
    }

    let sink = RecordingAppender::default();
    let logger = logforth_core::builder()
        .dispatch(|d| {
            d.filter(LevelFilter::Equal(Level::Warn))
                .append(sink.clone())
        })
        .dispatch(|d| d.filter(RejectDrop).append(sink.clone()))
        .build();
    let calls = CountCalls(AtomicUsize::new(0));
    assert!(logger.enabled(Level::Info));
    logforth_core::info!(logger, ["payload" = kv::serde(&calls)], "drop");
    assert!(sink.events().is_empty());
    assert_eq!(calls.0.load(Ordering::Relaxed), 0);

    let payload_calls = CountCalls(AtomicUsize::new(0));
    let payload = kv::serde(&payload_calls);
    assert_eq!(payload_calls.0.load(Ordering::Relaxed), 0);
    logforth_core::warn!(logger, ["payload" = kv::serde(&calls)], "{}", payload);
    let events = sink.events();
    assert_eq!(events.len(), 2);
    for event in events {
        event.record.with(|r| {
            let map = r.key_values().get("payload").unwrap().to_map().unwrap();
            assert_eq!(map.get("count").unwrap().to_u64(), Some(42));
            assert_eq!(r.payload().to_string(), r#"{"count": 42}"#);
        });
    }
    assert_eq!(calls.0.load(Ordering::Relaxed), 1);
    assert_eq!(payload_calls.0.load(Ordering::Relaxed), 1);

    assert_eq!(
        kv::serde("unsized str").log_value().view().to_str(),
        Some("unsized str")
    );

    assert_eq!(
        kv::serde(&FallibleSerialize).log_value().view().to_str(),
        Some("<serde error: cannot serialize secret>")
    );
}

impl Serialize for FallibleSerialize {
    fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
        Err(serde::ser::Error::custom("cannot serialize secret"))
    }
}

#[test]
fn serde_captures_structured_trees_and_degrades_gracefully_on_failure() {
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
    let root = owned.view().to_map().unwrap();

    assert!(matches!(root.get("unit").unwrap(), ValueView::None));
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

    // Round-trip `ValueOwned`, `KeyValues`, `DebugValue`, and `DisplayValue` through `Serialize`.
    let reserialized = ValueOwned::try_from_serde(&owned).unwrap();
    assert_eq!(
        reserialized
            .view()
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
    let kvs_map = serialized_kvs.view().to_map().unwrap();
    assert_eq!(kvs_map.get("dbg").unwrap().to_str(), Some("42"));
    assert_eq!(kvs_map.get("disp").unwrap().to_str(), Some("plain"));
    assert_eq!(
        ValueOwned::try_from_serde(&DebugValue::new(&7_u8))
            .unwrap()
            .view()
            .to_str(),
        Some("7")
    );
    assert_eq!(
        ValueOwned::from_serde(&DisplayValue::new(&"ok"))
            .view()
            .to_str(),
        Some("ok")
    );

    // Fallible `Serialize` implementations return `Err` or a non-panicking placeholder string.
    let err = ValueOwned::try_from_serde(&FallibleSerialize).unwrap_err();
    assert_eq!(err.message(), "cannot serialize secret");
    let fallback = ValueOwned::from_serde(&FallibleSerialize);
    assert_eq!(
        fallback.view().to_str(),
        Some("<serde error: cannot serialize secret>")
    );
}
