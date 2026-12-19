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
use std::thread;

use logforth_core::Logger;
use logforth_core::builder;
use logforth_core::context::Context;
use logforth_core::context::ContextFields;
use logforth_core::context::ThreadLocalContext;
use logforth_core::context::ThreadLocalGuard;
use logforth_core::error::Error;
use logforth_core::kv::Key;
use logforth_core::kv::Value;
use logforth_core::kv::Visitor;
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

#[test]
fn composite_contexts_borrow_local_fields_and_stop_on_error() {
    let base = ContextFields::new([("service", "billing")]);
    let request = String::from("req-42");
    let local = ScopedContext {
        key: "request",
        value: &request,
    };
    let sources: [&dyn Context; 2] = [&base, &local];
    assert_eq!(
        collect_context(&sources).unwrap(),
        [
            ("service".to_owned(), "billing".to_owned()),
            ("request".to_owned(), "req-42".to_owned()),
        ]
    );

    let failure = FailingContext::new("context read failed");
    let chain: [&dyn Context; 3] = [&base, &failure, &local];
    let mut visited = Vec::new();
    let err = chain
        .visit(&mut |key: Key, _: Value| {
            visited.push(key.as_str().to_owned());
            Ok(())
        })
        .unwrap_err();
    assert_eq!(err.message(), "context read failed");
    assert_eq!(visited, ["service"]);
}

#[test]
fn context_fields_preserve_duplicates_in_insertion_order() {
    let ctx = ContextFields::new([("z_key", 1_i32), ("a_key", 2_i32), ("z_key", 10_i32)]);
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
            logforth_core::info!(self.logger, "dtor-{}", self.tag);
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

    // Initialize on both sides of the context so one logger outlives its thread-local state.
    thread::spawn(move || {
        BEFORE_CONTEXT.with(|slot| {
            *slot.borrow_mut() = Some(TeardownLogger {
                logger: logger.clone(),
                held_guard: None,
                tag: "before",
            });
        });

        let guard = ThreadLocalContext::scope([("active", "yes")]);

        AFTER_CONTEXT.with(|slot| {
            *slot.borrow_mut() = Some(TeardownLogger {
                logger,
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
