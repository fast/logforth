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
use std::marker::PhantomData;
use std::rc::Rc;

use crate::context::Context;
use crate::context::visit_shadowed_frames;
use crate::error::Error;
use crate::kv::KeyOwned;
use crate::kv::ValueOwned;
use crate::kv::Visitor;

#[derive(Clone)]
struct ScopeFrame {
    id: u64,
    entries: Rc<[(KeyOwned, ValueOwned)]>,
}

impl AsRef<[(KeyOwned, ValueOwned)]> for ScopeFrame {
    fn as_ref(&self) -> &[(KeyOwned, ValueOwned)] {
        &self.entries
    }
}

struct ThreadLocalState {
    next_id: u64,
    frames: Option<Rc<Vec<ScopeFrame>>>,
}

impl ThreadLocalState {
    const fn new() -> Self {
        Self {
            next_id: 1,
            frames: None,
        }
    }
}

thread_local! {
    static THREAD_LOCAL_STATE: RefCell<ThreadLocalState> = const { RefCell::new(ThreadLocalState::new()) };
}

/// An RAII guard that removes scoped thread-local context entries when dropped, restoring any
/// previously shadowed values on the current thread.
///
/// This guard is `!Send` and `!Sync` because it operates on the creating thread's local storage.
#[must_use = "dropping the guard immediately restores the previous thread-local context state"]
#[derive(Debug)]
pub struct ThreadLocalGuard {
    id: u64,
    not_send: PhantomData<*const ()>,
}

impl Drop for ThreadLocalGuard {
    fn drop(&mut self) {
        if self.id == 0 {
            return;
        }
        let _ = THREAD_LOCAL_STATE.try_with(|state| {
            let mut state = state.borrow_mut();
            let frames = state.frames.as_mut()?;
            let idx = frames.iter().rposition(|frame| frame.id == self.id)?;
            Some(Rc::make_mut(frames).remove(idx))
        });
    }
}

/// A context that reads scoped key-value pairs from thread-local storage.
///
/// Active entries are managed through [`ThreadLocalContext::scope`].
///
/// # Examples
///
/// ```
/// use logforth_core::context::ThreadLocalContext;
///
/// let _guard = ThreadLocalContext::scope([("request_id", "req-42")]);
/// ```
#[derive(Default, Debug, Clone)]
#[non_exhaustive]
pub struct ThreadLocalContext {}

impl ThreadLocalContext {
    /// Creates a new [`ThreadLocalContext`].
    pub const fn new() -> Self {
        Self {}
    }

    /// Scopes key-value pairs on the current thread and returns an RAII guard that removes
    /// this scope when dropped.
    ///
    /// Nested scopes shadow outer values for the same key and restore them on drop, even if
    /// guards are dropped out of order.
    pub fn scope<K, V, I>(kvs: I) -> ThreadLocalGuard
    where
        K: Into<KeyOwned>,
        V: Into<ValueOwned>,
        I: IntoIterator<Item = (K, V)>,
    {
        let entries: Rc<[(KeyOwned, ValueOwned)]> =
            kvs.into_iter().map(|(k, v)| (k.into(), v.into())).collect();
        if entries.is_empty() {
            return ThreadLocalGuard {
                id: 0,
                not_send: PhantomData,
            };
        }

        let id = THREAD_LOCAL_STATE
            .try_with(|state| {
                let mut state = state.borrow_mut();
                let id = state.next_id;
                state.next_id += 1;
                Rc::make_mut(state.frames.get_or_insert_with(|| Rc::new(Vec::new())))
                    .push(ScopeFrame { id, entries });
                id
            })
            .unwrap_or(0);

        ThreadLocalGuard {
            id,
            not_send: PhantomData,
        }
    }
}

impl Context for ThreadLocalContext {
    fn visit(&self, visitor: &mut dyn Visitor) -> Result<(), Error> {
        let Some(frames) = THREAD_LOCAL_STATE
            .try_with(|state| {
                state
                    .borrow()
                    .frames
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
