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
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::task;
use std::task::Poll;

use crate::context::Context;
use crate::context::visit_shadowed_frames;
use crate::error::Error;
use crate::kv::KeyOwned;
use crate::kv::ValueOwned;
use crate::kv::Visitor;

type TaskLocalEntries = Arc<[(KeyOwned, ValueOwned)]>;

thread_local! {
    static TASK_LOCAL_MAP: RefCell<Option<Rc<Vec<TaskLocalEntries>>>> = const { RefCell::new(None) };
}

/// A [`Context`] that visits key-value pairs while a [`TaskLocalFuture`] is polled
/// or drops its inner future, including on cancellation.
///
/// Active entries are scoped through [`TaskLocalFutureExt::with_task_local_context`]. Nested scopes
/// shadow outer values for the same key and restore them when the inner future completes or is
/// dropped.
///
/// # Examples
///
/// ```
/// use logforth_core::context::TaskLocalContext;
///
/// const CTX: TaskLocalContext = TaskLocalContext::new();
/// # let _ = CTX;
/// ```
#[derive(Default, Debug, Clone)]
#[non_exhaustive]
pub struct TaskLocalContext {}

impl TaskLocalContext {
    /// Creates a new [`TaskLocalContext`].
    pub const fn new() -> Self {
        Self {}
    }
}

impl Context for TaskLocalContext {
    fn visit(&self, visitor: &mut dyn Visitor) -> Result<(), Error> {
        let Some(frames) = TASK_LOCAL_MAP
            .try_with(|map| {
                map.borrow()
                    .as_ref()
                    .filter(|frames| !frames.is_empty())
                    .cloned()
            })
            .ok()
            .flatten()
        else {
            return Ok(());
        };
        visit_shadowed_frames(&frames, visitor)
    }
}

/// Extension trait attaching scoped task-local context key-values to a [`Future`].
pub trait TaskLocalFutureExt: Future {
    /// Wraps `self` so `kvs` are visible to [`TaskLocalContext`] whenever the returned
    /// [`TaskLocalFuture`] is polled or drops its inner future, including on cancellation.
    ///
    /// Nested scopes shadow outer values for the same key and restore them when the inner future
    /// completes or is dropped. Duplicate keys within `kvs` resolve with last-entry-wins
    /// precedence.
    fn with_task_local_context<K, V, I>(self, kvs: I) -> TaskLocalFuture<Self>
    where
        Self: Sized,
        K: Into<KeyOwned>,
        V: Into<ValueOwned>,
        I: IntoIterator<Item = (K, V)>,
    {
        let context = kvs.into_iter().map(|(k, v)| (k.into(), v.into())).collect();
        TaskLocalFuture {
            future: Some(self),
            context,
        }
    }
}

impl<F: Future + ?Sized> TaskLocalFutureExt for F {}

/// A [`Future`] adapter that makes entries bound by [`TaskLocalFutureExt::with_task_local_context`]
/// visible to [`TaskLocalContext`] while polling or dropping the inner future, including on
/// cancellation.
///
/// Nested scopes shadow outer values for the same key and restore them when the inner future
/// completes or is dropped.
#[must_use = "futures do nothing unless you `.await` or poll them"]
#[derive(Debug, Clone)]
pub struct TaskLocalFuture<F> {
    future: Option<F>,
    context: TaskLocalEntries,
}

impl<F: Future> Future for TaskLocalFuture<F> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut task::Context<'_>) -> Poll<Self::Output> {
        #[expect(
            unsafe_code,
            reason = "structural pin projection of TaskLocalFuture::future"
        )]
        // SAFETY: `TaskLocalFuture` is not `#[repr(packed)]`, relies on auto `Unpin` (`F: Unpin`),
        // and `Drop` only clears `self.future = None` in place without moving `F`.
        let (mut future, context) = unsafe {
            let this = self.get_unchecked_mut();
            (Pin::new_unchecked(&mut this.future), &this.context)
        };

        let _guard = enter_task_local(context);
        let poll = future
            .as_mut()
            .as_pin_mut()
            .expect("TaskLocalFuture polled after completion")
            .poll(cx);
        if poll.is_ready() {
            future.set(None);
        }
        poll
    }
}

impl<F> Drop for TaskLocalFuture<F> {
    fn drop(&mut self) {
        // `is_some()` would borrow `&Option<F>` and retag a suspended `Freeze` coroutine as shared,
        // invalidating its internal `&mut` self-borrows before `self.future = None` drops it.
        let Some(_) = self.future else {
            return;
        };
        let _guard = enter_task_local(&self.context);
        self.future = None;
    }
}

fn enter_task_local(context: &TaskLocalEntries) -> Option<TaskLocalGuard> {
    if context.is_empty() {
        return None;
    }

    TASK_LOCAL_MAP
        .try_with(|map| {
            let mut slot = map.borrow_mut();
            Rc::make_mut(slot.get_or_insert_with(|| Rc::new(Vec::new()))).push(Arc::clone(context));
            TaskLocalGuard
        })
        .ok()
}

struct TaskLocalGuard;

impl Drop for TaskLocalGuard {
    fn drop(&mut self) {
        let _ = TASK_LOCAL_MAP.try_with(|map| {
            let mut slot = map.borrow_mut();
            Rc::make_mut(slot.as_mut()?).pop()
        });
    }
}
