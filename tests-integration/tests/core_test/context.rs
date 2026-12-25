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
use std::panic::AssertUnwindSafe;
use std::panic::catch_unwind;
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
fn thread_local_visit_supports_reentrant_scope_and_guard_drop() {
    let ctx = ThreadLocalContext::new();
    let keep = ThreadLocalContext::scope([("keep", "1"), ("scope", "keep")]);
    let mut removable = Some(ThreadLocalContext::scope([
        ("ephemeral", "1"),
        ("scope", "outer"),
    ]));
    let mut visited = Vec::new();
    ctx.visit(&mut |key: Key, value: Value| {
        if visited.is_empty() {
            drop(removable.take());
            let _nested = ThreadLocalContext::scope([("nested", "1"), ("scope", "inner")]);
            assert_eq!(
                collect_context(&ctx)?,
                [("keep", "1"), ("nested", "1"), ("scope", "inner")]
                    .map(|(k, v)| (k.to_owned(), v.to_owned()))
            );
        }
        visited.push((key.as_str().to_owned(), value.to_string()));
        Ok(())
    })
    .unwrap();
    assert_eq!(
        visited,
        [("keep", "1"), ("ephemeral", "1"), ("scope", "outer")]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
    );

    let result = catch_unwind(AssertUnwindSafe(|| {
        ctx.visit(&mut |_: Key, _: Value| {
            let _guard = ThreadLocalContext::scope([("scope", "unwound"), ("leaked", "no")]);
            panic!("unwind inside visitor");
        })
    }));
    assert!(result.is_err());
    assert_eq!(
        collect_context(&ctx).unwrap(),
        [("keep", "1"), ("scope", "keep")].map(|(k, v)| (k.to_owned(), v.to_owned()))
    );
    drop(keep);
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
