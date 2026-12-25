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
use logforth_core::context::TaskLocalFutureExt;
use logforth_core::error::Error;
use logforth_core::kv::Key;
use logforth_core::kv::Value;
use logforth_core::kv::ValueOwned;
use tests_integration::RecordingAppender;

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
        .context(TaskLocalContext::new())
        .append(sink.clone())
        .build();

    let make_worker = |logger: Logger, task_id: u64, tenant: &'static str| {
        async move {
            let mut id = None;
            TaskLocalContext::new()
                .visit(&mut |key: Key, value: Value| {
                    if key.as_str() == "task_id" {
                        id = value.to_u64();
                    }
                    Ok(())
                })
                .unwrap();
            assert_eq!(id, Some(task_id));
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

    let mut task_a = pin!(make_worker(logger.clone(), 1, "alpha"));
    let mut task_b = pin!(make_worker(logger.clone(), 2, "beta"));
    let mut cx = task::Context::from_waker(Waker::noop());

    assert_eq!(task_a.as_mut().poll(&mut cx), Poll::Pending);
    assert_eq!(task_b.as_mut().poll(&mut cx), Poll::Pending);
    logforth_core::info!(logger, "outside-poll");
    assert_eq!(task_b.as_mut().poll(&mut cx), Poll::Ready(2));
    assert_eq!(task_a.as_mut().poll(&mut cx), Poll::Ready(1));

    let thread_task = make_worker(logger.clone(), 3, "gamma");
    let out = thread::spawn(move || block_on_ready(thread_task))
        .join()
        .unwrap();
    assert_eq!(out, 3);

    let events = sink.events();
    assert_eq!(events.len(), 7);
    assert!(events[2].context.is_empty());
    for (before, after, id, tenant) in [
        (0, 4, "1", "alpha"),
        (1, 3, "2", "beta"),
        (5, 6, "3", "gamma"),
    ] {
        let expected = [
            ("task_id".to_owned(), id.to_owned()),
            ("tenant".to_owned(), tenant.to_owned()),
        ];
        assert_eq!(events[before].context, expected);
        assert_eq!(events[after].context, expected);
    }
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
            let err = TaskLocalContext::new()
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
fn visit_supports_reentrant_poll_cancellation_and_unwind() {
    struct LogOnDrop<'a>(&'a Logger, &'static str);

    impl Drop for LogOnDrop<'_> {
        fn drop(&mut self) {
            logforth_core::info!(self.0, "{}", self.1);
        }
    }

    let sink = RecordingAppender::default();
    let logger = LoggerBuilder::new()
        .context(TaskLocalContext::new())
        .append(sink.clone())
        .build();
    let task = |scope: &'static str, message| {
        std::future::ready(LogOnDrop(&logger, message)).with_task_local_context([("scope", scope)])
    };
    let outer = [("scope", "outer"), ("only_outer", "1")];
    block_on_ready(
        async {
            let mut visited = Vec::new();
            TaskLocalContext::new()
                .visit(&mut |key: Key, value: Value| {
                    if visited.is_empty() {
                        block_on_ready(
                            async { logforth_core::info!(logger, "polled-in-visit") }
                                .with_task_local_context([("scope", "polled")]),
                        );
                        drop(task("dropped", "dropped-in-visit"));
                    }
                    visited.push((key.as_str().to_owned(), value.to_string()));
                    Ok(())
                })
                .unwrap();
            assert_eq!(visited, outer.map(|(k, v)| (k.to_owned(), v.to_owned())));

            let result = catch_unwind(AssertUnwindSafe(|| {
                TaskLocalContext::new().visit(&mut |_: Key, _: Value| {
                    let _task = task("unwind", "dropped-on-unwind");
                    panic!("unwind inside visitor");
                })
            }));
            assert!(result.is_err());
            logforth_core::info!(logger, "after-unwind");
        }
        .with_task_local_context(outer),
    );

    assert_eq!(
        sink.messages(),
        [
            "polled-in-visit",
            "dropped-in-visit",
            "dropped-on-unwind",
            "after-unwind",
        ]
    );
    let events = sink.events();
    for (event, scope) in events.iter().zip(["polled", "dropped", "unwind"]) {
        assert_eq!(
            event.context,
            [
                ("only_outer".to_owned(), "1".to_owned()),
                ("scope".to_owned(), scope.to_owned()),
            ]
        );
    }
    assert_eq!(
        events[3].context,
        outer.map(|(k, v)| (k.to_owned(), v.to_owned()))
    );
}

#[test]
fn inner_future_drops_in_context_on_cancellation_and_completion() {
    struct LogOnDrop<'a> {
        logger: &'a Logger,
        inner: YieldOnce,
    }

    impl Future for LogOnDrop<'_> {
        type Output = ();

        fn poll(mut self: Pin<&mut Self>, cx: &mut task::Context<'_>) -> Poll<()> {
            Pin::new(&mut self.inner).poll(cx)
        }
    }

    impl Drop for LogOnDrop<'_> {
        fn drop(&mut self) {
            logforth_core::info!(self.logger, "drop");
        }
    }

    let sink = RecordingAppender::default();
    let logger = LoggerBuilder::new()
        .context(TaskLocalContext::new())
        .append(sink.clone())
        .build();
    let task = |scope: &'static str| {
        LogOnDrop {
            logger: &logger,
            inner: YieldOnce::default(),
        }
        .with_task_local_context([("scope", scope)])
    };

    block_on_ready(
        async {
            let mut cx = task::Context::from_waker(Waker::noop());
            logforth_core::info!(logger, "before");
            drop(task("unpolled"));
            logforth_core::info!(logger, "after-unpolled");
            {
                let mut pending = pin!(task("pending"));
                assert_eq!(pending.as_mut().poll(&mut cx), Poll::Pending);
            }
            logforth_core::info!(logger, "after-pending");
            let mut ready = pin!(task("ready"));
            assert_eq!(ready.as_mut().poll(&mut cx), Poll::Pending);
            assert_eq!(ready.as_mut().poll(&mut cx), Poll::Ready(()));
            logforth_core::info!(logger, "after-ready");
        }
        .with_task_local_context([("scope", "outer")]),
    );

    let events = sink.events();
    let scopes = [
        "outer", "unpolled", "outer", "pending", "outer", "ready", "outer",
    ];
    assert_eq!(events.len(), scopes.len());
    for (event, scope) in events.iter().zip(scopes) {
        assert_eq!(event.context, [("scope".to_owned(), scope.to_owned())]);
    }
}

#[test]
fn suspended_mutable_self_borrow_survives_repoll_and_cancellation() {
    struct IncrementOnDrop<'a>(&'a mut u32);

    impl Drop for IncrementOnDrop<'_> {
        fn drop(&mut self) {
            *self.0 += 1;
        }
    }

    async fn borrow_across_await(wait: impl Future<Output = ()>) -> u32 {
        let mut value = 0;
        let guard = IncrementOnDrop(&mut value);
        *guard.0 = 1;
        wait.await;
        *guard.0 += 1;
        drop(guard);
        value
    }

    let context = [("scope", "inner")];
    let ready = borrow_across_await(YieldOnce::default()).with_task_local_context(context);
    assert_eq!(block_on_ready(ready), 3);

    let pending =
        borrow_across_await(std::future::pending::<()>()).with_task_local_context(context);
    let mut cx = task::Context::from_waker(Waker::noop());
    assert_eq!(pin!(pending).poll(&mut cx), Poll::Pending);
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
