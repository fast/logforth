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

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
use std::thread;

use logforth_core::Logger;
use logforth_core::append::Append;
use logforth_core::builder;
use logforth_core::context::Context;
use logforth_core::context::ContextFields;
use logforth_core::context::ThreadLocalContext;
use logforth_core::context::ThreadLocalGuard;
use logforth_core::error::Error;
use logforth_core::kv::Key;
use logforth_core::kv::Value;
use logforth_core::kv::Visitor;
use logforth_core::record::Record;
use logforth_core::record::RecordBuilder;
use tests_integration::FailingContext;
use tests_integration::RecordingAppender;
use tests_integration::collect_context;

#[derive(Debug)]
struct ScopedContext<'a> {
    key: &'a str,
    value: &'a str,
}

impl Context for ScopedContext<'_> {
    fn visit(&self, visitor: &mut dyn Visitor) -> Result<(), Error> {
        visitor.visit(Key::borrowed(self.key), Value::str(self.value))
    }
}

#[derive(Debug)]
struct CountingContext {
    key: &'static str,
    value: &'static str,
    calls: AtomicUsize,
}

impl Context for CountingContext {
    fn visit(&self, visitor: &mut dyn Visitor) -> Result<(), Error> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        visitor.visit(Key::new(self.key), Value::static_str(self.value))
    }
}

#[derive(Debug)]
struct ScopedDecorator<A> {
    inner: A,
}

impl<A: Append> Append for ScopedDecorator<A> {
    fn append(&self, record: &Record, ctx: &dyn Context) -> Result<(), Error> {
        let dynamic_key = String::from("request_id");
        let dynamic_val = format!("req-{}", record.message().unwrap_or(format_args!("")));
        let extra = ScopedContext {
            key: &dynamic_key,
            value: &dynamic_val,
        };
        let chained: [&dyn Context; 2] = [ctx, &extra];
        self.inner.append(record, &chained)
    }
}

#[test]
fn composite_contexts_visit_in_order_chain_non_static_borrows_and_short_circuit() {
    let none_ctx: Option<ContextFields> = None;
    assert!(collect_context(&()).unwrap().is_empty());
    assert!(collect_context(&none_ctx).unwrap().is_empty());

    let mut first = ContextFields::new([("env", "prod")]);
    let second = ContextFields::new([("region", "us-east")]);
    let optional = Some(&mut first);
    let sources: [&dyn Context; 2] = [&optional, &second];
    assert_eq!(
        collect_context(&sources.as_slice()).unwrap(),
        [
            ("env".to_owned(), "prod".to_owned()),
            ("region".to_owned(), "us-east".to_owned()),
        ]
    );

    // Boxed context containers also accept non-`'static` stack-borrowed trait objects.
    let dynamic_key = String::from("scoped_box");
    let dynamic_val = String::from("local");
    let borrowed_boxes: Vec<Box<dyn Context + '_>> = vec![Box::new(ScopedContext {
        key: &dynamic_key,
        value: &dynamic_val,
    })];
    assert_eq!(
        collect_context(&borrowed_boxes).unwrap(),
        [("scoped_box".to_owned(), "local".to_owned())]
    );

    // Decorator chains stack-borrowed non-'static context onto pipeline context.
    let sink = RecordingAppender::default();
    let logger = builder()
        .context(ContextFields::new([("service", "billing")]))
        .append(ScopedDecorator {
            inner: sink.clone(),
        })
        .build();
    logger.log(&RecordBuilder::now().message(format_args!("42")).build());
    assert_eq!(
        sink.events()[0].context,
        [
            ("service".to_owned(), "billing".to_owned()),
            ("request_id".to_owned(), "req-42".to_owned()),
        ]
    );

    // Errors short-circuit remaining context sources.
    let trailing = CountingContext {
        key: "after",
        value: "unreachable",
        calls: AtomicUsize::new(0),
    };
    let err = collect_context(&[
        &FailingContext::new("context read failed") as &dyn Context,
        &trailing,
    ])
    .unwrap_err();
    assert_eq!(err.message(), "context read failed");
    assert_eq!(trailing.calls.load(Ordering::Relaxed), 0);
}

#[test]
fn context_fields_preserves_insertion_order() {
    let empty = ContextFields::default();
    assert!(empty.is_empty());
    assert_eq!(empty.len(), 0);
    assert!(collect_context(&empty).unwrap().is_empty());

    let ctx = ContextFields::new([("z_key", 1_i32), ("a_key", 2_i32), ("z_key", 10_i32)]);
    assert_eq!(ctx.len(), 3);
    assert!(!ctx.is_empty());
    assert_eq!(
        collect_context(&ctx).unwrap(),
        [
            ("z_key".to_owned(), "1".to_owned()),
            ("a_key".to_owned(), "2".to_owned()),
            ("z_key".to_owned(), "10".to_owned()),
        ]
    );
}

#[test]
fn thread_local_scopes_deduplicate_shadow_restore_out_of_order_and_isolate_threads() {
    let ctx = ThreadLocalContext::default();

    let assert_entries = |expected: &[(&str, &str)]| {
        let entries = collect_context(&ctx).unwrap();
        assert_eq!(entries.len(), expected.len());
        let actual: BTreeMap<_, _> = entries
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        assert_eq!(actual, expected.iter().copied().collect());
    };

    let empty_guard = ThreadLocalContext::scope(std::iter::empty::<(&str, &str)>());
    assert!(collect_context(&ctx).unwrap().is_empty());
    drop(empty_guard);

    // Duplicate keys within a single scope frame keep only the last entry.
    let outer = ThreadLocalContext::scope([
        ("dup", "first"),
        ("tenant", "acme"),
        ("dup", "second"),
        ("request", "outer"),
    ]);
    assert_entries(&[("tenant", "acme"), ("dup", "second"), ("request", "outer")]);

    // Other threads do not observe the current thread's context scopes.
    thread::spawn(|| {
        let worker_ctx = ThreadLocalContext::default();
        assert!(collect_context(&worker_ctx).unwrap().is_empty());
        let _worker_scope = ThreadLocalContext::scope([("tenant", "worker-only")]);
        assert_eq!(
            collect_context(&worker_ctx).unwrap(),
            [("tenant".to_owned(), "worker-only".to_owned())]
        );
    })
    .join()
    .unwrap();

    // Nested scope shadows `request` and restores on drop.
    let inner = ThreadLocalContext::scope([("request", "inner"), ("step", "auth")]);
    assert_entries(&[
        ("tenant", "acme"),
        ("dup", "second"),
        ("request", "inner"),
        ("step", "auth"),
    ]);
    drop(inner);
    assert_entries(&[("tenant", "acme"), ("dup", "second"), ("request", "outer")]);
    drop(outer);
    assert!(collect_context(&ctx).unwrap().is_empty());

    // Out-of-order guard drop removes the outer frame while retaining the inner frame.
    let outer = ThreadLocalContext::scope([("tenant", "acme"), ("request", "outer")]);
    let inner = ThreadLocalContext::scope([("request", "inner")]);
    drop(outer);
    assert_entries(&[("request", "inner")]);
    drop(inner);
    assert!(collect_context(&ctx).unwrap().is_empty());
}

#[test]
fn thread_local_context_degrades_to_empty_during_tls_destructor_teardown() {
    struct TeardownLogger {
        logger: Logger,
        held_guard: Option<ThreadLocalGuard>,
        tag: &'static str,
    }

    impl Drop for TeardownLogger {
        fn drop(&mut self) {
            drop(self.held_guard.take());
            let _ephemeral = ThreadLocalContext::scope([("teardown", self.tag)]);
            self.logger.log(
                &RecordBuilder::now()
                    .message(format_args!("dtor-{}", self.tag))
                    .build(),
            );
        }
    }

    thread_local! {
        static BEFORE_CONTEXT: RefCell<Option<TeardownLogger>> = const { RefCell::new(None) };
        static AFTER_CONTEXT: RefCell<Option<TeardownLogger>> = const { RefCell::new(None) };
    }

    let sink = RecordingAppender::default();
    let logger = builder()
        .context(ThreadLocalContext::default())
        .append(sink.clone())
        .build();

    let thread_logger = logger.clone();
    // Register destructors both before and after `ThreadLocalContext::scope` initializes its
    // own TLS key so at least one destructor executes after `THREAD_LOCAL_STATE` is destroyed,
    // regardless of platform TLS destruction order.
    thread::spawn(move || {
        BEFORE_CONTEXT.with(|slot| {
            *slot.borrow_mut() = Some(TeardownLogger {
                logger: thread_logger.clone(),
                held_guard: None,
                tag: "before",
            });
        });

        let guard = ThreadLocalContext::scope([("active", "yes")]);

        AFTER_CONTEXT.with(|slot| {
            *slot.borrow_mut() = Some(TeardownLogger {
                logger: thread_logger,
                held_guard: Some(guard),
                tag: "after",
            });
        });
    })
    .join()
    .expect("TLS destructor logging and guard drop must not panic");

    let mut messages = sink.messages();
    messages.sort();
    assert_eq!(messages, ["dtor-after", "dtor-before"]);
}

#[test]
fn thread_local_scopes_preserve_order_and_shadowing_across_dedup_threshold() {
    let ctx = ThreadLocalContext::new();

    for total_entries in [16usize, 17, 200] {
        // Build nested frames totaling `total_entries` with both within-frame duplicates,
        // cross-frame shadowing, and interleaved empty frames.
        let mut frame1 = vec![
            ("z_shared".to_owned(), "outer".to_owned()),
            ("in_frame_dup".to_owned(), "first".to_owned()),
            ("a_outer".to_owned(), "v0".to_owned()),
            ("in_frame_dup".to_owned(), "second".to_owned()),
        ];
        let mut frame2 = vec![
            ("z_shared".to_owned(), "mid".to_owned()),
            ("m_mid".to_owned(), "v1".to_owned()),
        ];
        let mut frame3 = vec![
            ("z_shared".to_owned(), "inner".to_owned()),
            ("b_inner".to_owned(), "v2".to_owned()),
        ];

        let remaining = total_entries - (frame1.len() + frame2.len() + frame3.len());
        for i in 0..remaining {
            let pair = (format!("k_{i:03}"), format!("val_{i}"));
            match i % 3 {
                0 => frame1.push(pair),
                1 => frame2.push(pair),
                _ => frame3.push(pair),
            }
        }

        let mut expected = Vec::new();
        expected.push(("a_outer".to_owned(), "v0".to_owned()));
        expected.push(("in_frame_dup".to_owned(), "second".to_owned()));
        for i in (0..remaining).filter(|i| i % 3 == 0) {
            expected.push((format!("k_{i:03}"), format!("val_{i}")));
        }
        expected.push(("m_mid".to_owned(), "v1".to_owned()));
        for i in (0..remaining).filter(|i| i % 3 == 1) {
            expected.push((format!("k_{i:03}"), format!("val_{i}")));
        }
        expected.push(("z_shared".to_owned(), "inner".to_owned()));
        expected.push(("b_inner".to_owned(), "v2".to_owned()));
        for i in (0..remaining).filter(|i| i % 3 == 2) {
            expected.push((format!("k_{i:03}"), format!("val_{i}")));
        }

        let _empty0 = ThreadLocalContext::scope(std::iter::empty::<(&str, &str)>());
        let _g1 = ThreadLocalContext::scope(frame1);
        let _empty1 = ThreadLocalContext::scope(std::iter::empty::<(&str, &str)>());
        let _g2 = ThreadLocalContext::scope(frame2);
        let _g3 = ThreadLocalContext::scope(frame3);
        let _empty2 = ThreadLocalContext::scope(std::iter::empty::<(&str, &str)>());

        assert_eq!(
            collect_context(&ctx).unwrap(),
            expected,
            "exact outer-to-inner order mismatch for total_entries={total_entries}"
        );

        // Visitor errors short-circuit without altering active frames.
        let mut visited = Vec::new();
        let err = ctx
            .visit(&mut |k: Key, v: Value| {
                visited.push((k.as_str().to_owned(), v.to_string()));
                if visited.len() == 2 {
                    return Err(Error::new("stop at second"));
                }
                Ok(())
            })
            .unwrap_err();
        assert_eq!(err.message(), "stop at second");
        assert_eq!(visited, expected[..2]);
        assert_eq!(collect_context(&ctx).unwrap(), expected);
    }

    assert!(collect_context(&ctx).unwrap().is_empty());
}
