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
use std::future::ready;
use std::pin::Pin;
use std::pin::pin;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::Mutex;
use std::task::Context;
use std::task::Poll;
use std::task::Waker;

use logforth_core::builder;
use logforth_core::filter::LevelFilter;
use logforth_core::kv;
use logforth_core::kv::LogValue;
use logforth_core::kv::Value;
use logforth_core::record::Level;
use tests_integration::RecordingAppender;

#[no_implicit_prelude]
mod no_prelude {
    pub fn emit(logger: &::logforth_core::Logger) {
        ::logforth_core::info!(logger, "no prelude plain");
        ::logforth_core::info!(logger, ["k" = 1_i32, "s" = "ok"], "no prelude kv");
    }
}

struct CustomNonCopy(String);

impl LogValue for CustomNonCopy {
    fn log_value(&self) -> Value<'_> {
        Value::str(self.0.as_str())
    }
}

#[test]
fn all_macro_levels_and_argument_forms_capture_callsite_location_and_fields() {
    let sink = RecordingAppender::default();
    let logger = builder().append(sink.clone()).build();
    let wrapped = Arc::new(logger.clone());

    let expected_line = line!() + 1;
    logforth_core::trace!(logger, "trace {}", 1,);
    logforth_core::debug!(&logger, ["k" = "v",], "debug");
    logforth_core::info!(wrapped, ["id" = 20],);
    logforth_core::warn!(logger, [], "");
    logforth_core::error!(logger, []);
    logforth_core::fatal!(logger, ["fatal" = true], "fatal event");
    logforth_core::log!(logger, Level::Info3, ["custom" = 3], "custom level");

    let events = sink.events();
    let actual: Vec<_> = events
        .iter()
        .map(|event| {
            let record = event.record.as_record();
            (
                record.level(),
                record.message().map(|m| m.as_str().unwrap()),
            )
        })
        .collect();
    assert_eq!(
        actual,
        [
            (Level::Trace, Some("trace 1")),
            (Level::Debug, Some("debug")),
            (Level::Info, None),
            (Level::Warn, Some("")),
            (Level::Error, None),
            (Level::Fatal, Some("fatal event")),
            (Level::Info3, Some("custom level")),
        ]
    );

    let location = events[0].record.as_record();
    assert_eq!(location.event_name(), None);
    assert_eq!(location.module_path_static(), Some(module_path!()));
    assert_eq!(location.file_static(), Some(file!()));
    assert_eq!(location.line(), Some(expected_line));
    assert!(location.column().is_some());

    let fields = events[2].record.as_record().attributes();
    let (key, value) = fields.iter().next().unwrap();
    assert_eq!(key.to_static_str(), Some("id"));
    assert_eq!(value.to_i64(), Some(20));
}

#[test]
fn named_events_keep_their_source_and_business_fields_across_capture() {
    let sink = RecordingAppender::default();
    let logger = builder().append(sink.clone()).build();
    logforth_core::info!(logger, name: "service.ready");
    {
        let name = String::from("batch.completed");
        logforth_core::info!(logger, name: name, ["event_name" = "order"], "processed {name}");
    }
    logforth_core::info!(logger, name: "", ["event_name" = "user input"]);

    let events = sink.events();
    let ready = events[0].record.as_record();
    assert_eq!(ready.event_name_static(), Some("service.ready"));
    assert_eq!(ready.module_path_static(), Some(module_path!()));
    assert!(ready.message().is_none());

    let batch = events[1].record.as_record();
    assert_eq!(batch.event_name(), Some("batch.completed"));
    assert_eq!(batch.event_name_static(), None);
    assert_eq!(
        batch.message().unwrap().as_str(),
        Some("processed batch.completed")
    );
    assert_eq!(
        batch.attributes().get("event_name").unwrap().to_str(),
        Some("order")
    );
    assert_eq!(events[2].record.as_record().event_name(), None);
}

#[test]
fn macro_captures_string_provenance_and_mixed_expressions() {
    const CONST_STR: &str = "constant";
    let sink = RecordingAppender::default();
    let logger = builder().append(sink.clone()).build();
    let label = String::from("local");
    let borrowed = label.as_str();
    let n = 5;

    logforth_core::info!(
        logger,
        [
            "literal" = "lit",
            "raw" = r#"raw"#,
            "borrowed" = borrowed,
            "constant" = Value::static_str(CONST_STR),
            "neg" = -n,
            "neg_sum" = -(n + 1),
            "minus_one" = -1,
            "min_i8" = -128i8,
            "bytes" = b"hi",
            "block" = const { 3 },
            "bool" = true,
        ]
    );

    let events = sink.events();
    let r = events[0].record.as_record();
    let fields = r.attributes();
    for (key, expected) in [("literal", "lit"), ("raw", "raw"), ("constant", CONST_STR)] {
        assert_eq!(fields.get(key).unwrap().to_static_str(), Some(expected));
    }
    let local = fields.get("borrowed").unwrap();
    assert_eq!(local.to_str(), Some("local"));
    assert_eq!(local.to_static_str(), None);
    for (key, expected) in [
        ("neg", -5),
        ("neg_sum", -6),
        ("minus_one", -1),
        ("min_i8", -128),
        ("block", 3),
    ] {
        assert_eq!(fields.get(key).unwrap().to_i64(), Some(expected));
    }
    assert_eq!(fields.get("bytes").unwrap().to_bytes(), Some(&b"hi"[..]));
    assert_eq!(fields.get("bool").unwrap().to_bool(), Some(true));
}

#[test]
fn macro_borrows_mutable_references_during_capture() {
    let sink = RecordingAppender::default();
    let logger = builder().append(sink.clone()).build();
    let count = &mut 7_u64;
    let label = &mut String::from("before");
    let optional = Some(&mut 11_u64);

    logforth_core::info!(
        logger,
        ["count" = count, "label" = label, "optional" = optional]
    );
    *count += 1;
    label.clear();
    if let Some(v) = optional {
        *v += 1;
    }

    let events = sink.events();
    let r = events[0].record.as_record();
    let kvs = r.attributes();
    assert_eq!(kvs.get("count").unwrap().to_u64(), Some(7));
    assert_eq!(kvs.get("label").unwrap().to_str(), Some("before"));
    assert_eq!(kvs.get("optional").unwrap().to_u64(), Some(11));
}

#[test]
fn macro_evaluates_logger_and_level_once_and_skips_disabled_arguments() {
    let sink = RecordingAppender::default();
    let logger = builder()
        .filter(LevelFilter::MoreSevereEqual(Level::Info))
        .append(sink.clone())
        .append(sink.clone())
        .build();

    fn counted<T>(calls: &Cell<u32>, value: T) -> T {
        calls.set(calls.get() + 1);
        value
    }

    for (level, enabled) in [(Level::Debug, false), (Level::Info, true)] {
        let logger_calls = Cell::new(0);
        let level_calls = Cell::new(0);
        let name_calls = Cell::new(0);
        let field_calls = Cell::new(0);
        let arg_calls = Cell::new(0);
        logforth_core::log!(
            counted(&logger_calls, logger.clone()),
            counted(&level_calls, level),
            name: counted(&name_calls, String::from("request.finished")),
            ["kv" = counted(&field_calls, 42)],
            "msg {}",
            counted(&arg_calls, 1),
        );
        assert_eq!(logger_calls.get(), 1);
        assert_eq!(level_calls.get(), 1);
        assert_eq!(name_calls.get(), u32::from(enabled));
        assert_eq!(field_calls.get(), u32::from(enabled));
        assert_eq!(arg_calls.get(), u32::from(enabled));
    }
    assert_eq!(sink.messages(), ["msg 1", "msg 1"]);
}

#[test]
fn macro_borrows_non_copy_locals_releases_level_guards_and_respects_hygiene() {
    #[expect(
        dead_code,
        reason = "guards macro expansion against method-syntax hijacking"
    )]
    trait Hijack: Sized {
        fn log_value(&self) -> Value<'static> {
            Value::none()
        }
    }
    impl<T> Hijack for T {}

    const LOC: u32 = 9;

    let sink = RecordingAppender::default();
    let logger = builder().append(sink.clone()).build();
    let mut label = String::from("owned");
    let custom = CustomNonCopy(String::from("custom"));
    let level = Mutex::new(Level::Info);
    logforth_core::log!(
        logger,
        *level.lock().unwrap(),
        ["label" = label, "custom" = custom],
        "{LOC} {label} unlocked={}",
        level.try_lock().is_ok(),
    );
    label.clear();
    no_prelude::emit(&logger);

    let events = sink.events();
    let fields = events[0].record.as_record().attributes();
    assert_eq!(fields.get("label").unwrap().to_str(), Some("owned"));
    assert_eq!(
        fields.get("custom").unwrap().to_str(),
        Some(custom.0.as_str())
    );
    assert_eq!(
        sink.messages(),
        ["9 owned unlocked=true", "no prelude plain", "no prelude kv"]
    );
    assert_eq!(
        events[2]
            .record
            .as_record()
            .attributes()
            .get("k")
            .unwrap()
            .to_i64(),
        Some(1)
    );
}

#[test]
fn macro_releases_logger_guard_after_cloning_and_accepts_a_direct_guard() {
    let sink = RecordingAppender::default();
    let mutex_logger = Mutex::new(builder().append(sink.clone()).build());
    let unlocked = || mutex_logger.try_lock().is_ok();

    logforth_core::info!(
        mutex_logger.lock().unwrap().clone(),
        ["unlocked" = unlocked()],
        "unlocked={}",
        unlocked(),
    );
    logforth_core::info!(mutex_logger.lock().unwrap(), "direct guard");

    let events = sink.events();
    let r = events[0].record.as_record();
    assert_eq!(
        r.attributes().get("unlocked").unwrap().to_bool(),
        Some(true)
    );
    assert_eq!(r.message().unwrap().to_string(), "unlocked=true");
    let r = events[1].record.as_record();
    assert_eq!(r.message().unwrap().to_string(), "direct guard");
}

#[test]
fn macro_accepts_non_sync_and_non_send_kv_adapters() {
    #[derive(serde::Serialize)]
    struct CellWrapper(Cell<u32>);

    let sink = RecordingAppender::default();
    let logger = builder().append(sink.clone()).build();
    let boxed_err: Box<dyn std::error::Error> = "oops".into();
    let rc = Rc::new("local");
    let cell_wrapper = CellWrapper(Cell::new(7));

    logforth_core::info!(
        logger,
        [
            "user" = kv::display(format_args!("user-{}", 42)),
            "error" = kv::display(&boxed_err),
            "name" = kv::debug(&rc),
            "length" = kv::lazy(|| rc.len()),
            "count" = kv::serde(&cell_wrapper),
        ]
    );

    let events = sink.events();
    let r = events[0].record.as_record();
    let fields = r.attributes();
    assert_eq!(fields.get("user").unwrap().to_str(), Some("user-42"));
    assert_eq!(fields.get("error").unwrap().to_str(), Some("oops"));
    assert_eq!(fields.get("name").unwrap().to_str(), Some("\"local\""));
    assert_eq!(fields.get("length").unwrap().to_u64(), Some(5));
    assert_eq!(fields.get("count").unwrap().to_u64(), Some(7));
}

#[test]
fn async_logging_remains_send_when_no_field_is_held_across_await() {
    let sink = RecordingAppender::default();
    let logger = builder().append(sink.clone()).build();
    let task = async move {
        logforth_core::info!(ready(logger.clone()).await, "logger");
        let count = Cell::new(2_u64);
        logforth_core::info!(
            logger,
            [
                "next" = ready(count.get()).await,
                "count" = kv::lazy(|| count.get())
            ]
        );
        logforth_core::info!(logger, name: "job.completed", "completed {}", ready("ok").await);
    };
    let task: Pin<&mut (dyn Future<Output = ()> + Send)> = pin!(task);
    assert_eq!(
        task.poll(&mut Context::from_waker(Waker::noop())),
        Poll::Ready(())
    );

    assert_eq!(sink.messages(), ["logger", "", "completed ok"]);
    let events = sink.events();
    let fields = events[1].record.as_record().attributes();
    assert_eq!(fields.get("next").unwrap().to_u64(), Some(2));
    assert_eq!(fields.get("count").unwrap().to_u64(), Some(2));
}
