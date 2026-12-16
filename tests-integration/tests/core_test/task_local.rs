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
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::panic::catch_unwind;
use std::pin::Pin;
use std::pin::pin;
use std::task;
use std::task::Poll;
use std::task::Waker;
use std::thread;

use logforth_core::Logger;
use logforth_core::LoggerBuilder;
use logforth_core::context::Context;
use logforth_core::context::TaskLocalContext;
use logforth_core::context::TaskLocalFuture;
use logforth_core::context::TaskLocalFutureExt;
use logforth_core::error::Error;
use logforth_core::kv::Key;
use logforth_core::kv::Value;
use logforth_core::kv::ValueOwned;
use tests_integration::RecordingAppender;
use tests_integration::collect_context;

const CONST_TASK_CONTEXT: TaskLocalContext = TaskLocalContext::new();

#[derive(Default)]
struct YieldOnce {
    yielded: bool,
}

impl Future for YieldOnce {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, _: &mut task::Context<'_>) -> Poll<()> {
        if self.yielded {
            Poll::Ready(())
        } else {
            self.yielded = true;
            Poll::Pending
        }
    }
}

fn block_on_ready<F: Future>(fut: F) -> F::Output {
    let mut fut = pin!(fut);
    let mut cx = task::Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(out) = fut.as_mut().poll(&mut cx) {
            return out;
        }
    }
}

#[test]
fn interleaved_tasks_isolate_contexts_across_yield_points_and_threads() {
    let sink = RecordingAppender::default();
    let logger = LoggerBuilder::new()
        .context(CONST_TASK_CONTEXT.clone())
        .append(sink.clone())
        .build();

    let make_worker = |logger: Logger, task_id: u64, tenant: &'static str| {
        async move {
            logforth_core::info!(logger, "before-yield");
            YieldOnce::default().await;
            logforth_core::info!(logger, "after-yield");
            task_id
        }
        .with_task_local_context([
            ("task_id", ValueOwned::from(task_id)),
            ("tenant", ValueOwned::from(tenant)),
        ])
    };

    let task_a: TaskLocalFuture<_> = make_worker(logger.clone(), 1, "alpha");
    let task_b: TaskLocalFuture<_> = make_worker(logger.clone(), 2, "beta");
    let mut task_a = pin!(task_a);
    let mut task_b = pin!(task_b);
    let mut cx = task::Context::from_waker(Waker::noop());

    // Poll A to `Pending`, then B to `Pending`, verify outside-of-poll context is empty, then
    // resume B and A in reverse order.
    assert_eq!(task_a.as_mut().poll(&mut cx), Poll::Pending);
    assert_eq!(task_b.as_mut().poll(&mut cx), Poll::Pending);
    logforth_core::info!(logger, "outside-poll");
    assert_eq!(task_b.as_mut().poll(&mut cx), Poll::Ready(2));
    assert_eq!(task_a.as_mut().poll(&mut cx), Poll::Ready(1));

    // Also verify `TaskLocalFuture` is `Send` and isolated across OS threads.
    let thread_task = make_worker(logger.clone(), 3, "gamma");
    let out = thread::spawn(move || block_on_ready(thread_task))
        .join()
        .unwrap();
    assert_eq!(out, 3);

    let events = sink.events();
    assert_eq!(events.len(), 7);
    assert_eq!(
        events[0].context,
        [
            ("task_id".to_owned(), "1".to_owned()),
            ("tenant".to_owned(), "alpha".to_owned()),
        ]
    );
    assert_eq!(
        events[1].context,
        [
            ("task_id".to_owned(), "2".to_owned()),
            ("tenant".to_owned(), "beta".to_owned()),
        ]
    );
    assert!(events[2].context.is_empty());
    assert_eq!(
        events[3].context,
        [
            ("task_id".to_owned(), "2".to_owned()),
            ("tenant".to_owned(), "beta".to_owned()),
        ]
    );
    assert_eq!(
        events[4].context,
        [
            ("task_id".to_owned(), "1".to_owned()),
            ("tenant".to_owned(), "alpha".to_owned()),
        ]
    );
    assert_eq!(
        events[5].context,
        [
            ("task_id".to_owned(), "3".to_owned()),
            ("tenant".to_owned(), "gamma".to_owned()),
        ]
    );

    block_on_ready(
        async {
            let mut saw_typed_u64 = false;
            CONST_TASK_CONTEXT
                .visit(&mut |k: Key, v: Value| {
                    if k.as_str() == "task_id" {
                        assert_eq!(v.to_u64(), Some(7));
                        assert_eq!(v.to_str(), None);
                        saw_typed_u64 = true;
                    }
                    Ok(())
                })
                .unwrap();
            assert!(saw_typed_u64);
        }
        .with_task_local_context([("task_id", 7_u64)]),
    );
}

#[test]
fn nested_scopes_deduplicate_shadow_restore_and_recover_from_panics_and_visitor_errors() {
    let sink = RecordingAppender::default();
    let logger = LoggerBuilder::new()
        .context(TaskLocalContext::default())
        .append(sink.clone())
        .build();

    block_on_ready(
        async {
            logforth_core::info!(logger, "outer-before");

            async {
                YieldOnce::default().await;
                logforth_core::info!(logger, "inner");
            }
            .with_task_local_context([("req", "inner"), ("step", "db")])
            .await;

            // Empty inner scope does not clobber outer entries.
            async {
                logforth_core::info!(logger, "empty-inner");
            }
            .with_task_local_context(std::iter::empty::<(&str, &str)>())
            .await;

            let panic_res = catch_unwind(AssertUnwindSafe(|| {
                block_on_ready(
                    async {
                        panic!("boom inside task scope");
                    }
                    .with_task_local_context([("req", "panicked"), ("leaked", "no")]),
                );
            }));
            assert!(panic_res.is_err());

            logforth_core::info!(logger, "outer-after");

            // Visitor errors propagate cleanly without corrupting the frame stack.
            let mut visited = 0usize;
            let err = CONST_TASK_CONTEXT
                .visit(&mut |_: Key, _: Value| {
                    visited += 1;
                    Err(Error::new("stop visit"))
                })
                .unwrap_err();
            assert_eq!(visited, 1);
            assert_eq!(err.message(), "stop visit");
        }
        .with_task_local_context([
            ("dup", "first"),
            ("tenant", "acme"),
            ("dup", "second"),
            ("req", "outer"),
        ]),
    );

    let events = sink.events();
    assert_eq!(events.len(), 4);

    let outer = BTreeMap::from([("tenant", "acme"), ("dup", "second"), ("req", "outer")]);
    let mut inner = outer.clone();
    inner.extend([("req", "inner"), ("step", "db")]);
    for (event, expected) in events.iter().zip([&outer, &inner, &outer, &outer]) {
        let entries = &event.context;
        assert_eq!(entries.len(), expected.len());
        let actual: BTreeMap<_, _> = entries
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        assert_eq!(&actual, expected);
    }
}

#[test]
fn task_local_context_degrades_to_empty_during_tls_destructor_teardown() {
    struct TeardownPoller {
        logger: Logger,
        tag: &'static str,
    }

    impl Drop for TeardownPoller {
        fn drop(&mut self) {
            let logger = self.logger.clone();
            let tag = self.tag;
            block_on_ready(
                async move {
                    logforth_core::info!(logger, "dtor-{tag}");
                }
                .with_task_local_context([("teardown", tag)]),
            );
        }
    }

    thread_local! {
        static BEFORE_TASK: RefCell<Option<TeardownPoller>> = const { RefCell::new(None) };
        static AFTER_TASK: RefCell<Option<TeardownPoller>> = const { RefCell::new(None) };
    }

    let sink = RecordingAppender::default();
    let logger = LoggerBuilder::new()
        .context(TaskLocalContext::new())
        .append(sink.clone())
        .build();

    let thread_logger = logger.clone();
    thread::spawn(move || {
        BEFORE_TASK.with(|slot| {
            *slot.borrow_mut() = Some(TeardownPoller {
                logger: thread_logger.clone(),
                tag: "before",
            });
        });

        block_on_ready(async {}.with_task_local_context([("init", "1")]));

        AFTER_TASK.with(|slot| {
            *slot.borrow_mut() = Some(TeardownPoller {
                logger: thread_logger,
                tag: "after",
            });
        });
    })
    .join()
    .expect("TLS destructor task polling and logging must not panic");

    let mut messages = sink.messages();
    messages.sort();
    assert_eq!(messages, ["dtor-after", "dtor-before"]);
}

#[test]
fn task_local_scopes_preserve_order_and_shadowing_across_dedup_threshold() {
    for total_entries in [16usize, 17, 200] {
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

        block_on_ready(
            async {
                async {
                    async {
                        async {
                            assert_eq!(
                                collect_context(&CONST_TASK_CONTEXT).unwrap(),
                                expected,
                                "exact outer-to-inner order mismatch for total_entries={total_entries}"
                            );

                            // Visitor errors short-circuit without altering active frames.
                            let mut visited = Vec::new();
                            let err = CONST_TASK_CONTEXT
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
                            assert_eq!(collect_context(&CONST_TASK_CONTEXT).unwrap(), expected);
                        }
                        .with_task_local_context(std::iter::empty::<(&str, &str)>())
                        .await;
                    }
                    .with_task_local_context(frame3)
                    .await;
                }
                .with_task_local_context(frame2)
                .await;
            }
            .with_task_local_context(frame1),
        );
    }

    assert!(collect_context(&CONST_TASK_CONTEXT).unwrap().is_empty());
}
