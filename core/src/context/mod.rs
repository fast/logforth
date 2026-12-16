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

//! Context sources that enrich log records with key-value pairs.
//!
//! [`Context`] omits a `'static` supertrait bound so decorating appenders and layouts can chain
//! per-call context onto incoming `ctx` (for example, `&[ctx, &extra]`), while
//! [`LoggerBuilder::context`](crate::LoggerBuilder::context),
//! [`Logger::with_context`](crate::Logger::with_context), and
//! [`WithContext`](crate::append::WithContext) store context and require `'static`.
//!
//! Built-in implementations forward `&T`, `&mut T`, `Box<T>`, and `Arc<T>`, and compose `()` for
//! empty context, `Option<T>`, `[T]`, `[T; N]`, and `Vec<T>` sequentially.

use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;

use crate::error::Error;
use crate::kv;

mod fields;
pub use self::fields::ContextFields;

mod task_local;
pub use self::task_local::TaskLocalContext;
pub use self::task_local::TaskLocalFuture;
pub use self::task_local::TaskLocalFutureExt;

mod thread_local;
pub use self::thread_local::ThreadLocalContext;
pub use self::thread_local::ThreadLocalGuard;

mod impls;

/// A source of contextual key-value pairs for log records.
pub trait Context: fmt::Debug + Send + Sync {
    /// Visits context key-value pairs with `visitor`.
    ///
    /// This method may be called multiple times for a single log record and should remain
    /// side-effect-free.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] if reading context fails or `visitor` returns an error,
    /// stopping traversal.
    fn visit(&self, visitor: &mut dyn kv::Visitor) -> Result<(), Error>;
}

impl<T: Context + ?Sized> Context for Box<T> {
    fn visit(&self, visitor: &mut dyn kv::Visitor) -> Result<(), Error> {
        (**self).visit(visitor)
    }
}

impl<T: Context + ?Sized> Context for Arc<T> {
    fn visit(&self, visitor: &mut dyn kv::Visitor) -> Result<(), Error> {
        (**self).visit(visitor)
    }
}

impl<T: Context + ?Sized> Context for &T {
    fn visit(&self, visitor: &mut dyn kv::Visitor) -> Result<(), Error> {
        (**self).visit(visitor)
    }
}

impl<T: Context + ?Sized> Context for &mut T {
    fn visit(&self, visitor: &mut dyn kv::Visitor) -> Result<(), Error> {
        (**self).visit(visitor)
    }
}

const SMALL_FRAME_ENTRY_LIMIT: usize = 16;

fn visit_shadowed_frames<F>(frames: &[F], visitor: &mut dyn kv::Visitor) -> Result<(), Error>
where
    F: AsRef<[(kv::KeyOwned, kv::ValueOwned)]>,
{
    let total_entries: usize = frames.iter().map(|frame| frame.as_ref().len()).sum();
    if total_entries == 0 {
        return Ok(());
    }

    if total_entries <= SMALL_FRAME_ENTRY_LIMIT {
        for (frame_idx, frame) in frames.iter().enumerate() {
            let entries = frame.as_ref();
            let inner_frames = &frames[frame_idx + 1..];
            for (entry_idx, (key, value)) in entries.iter().enumerate() {
                let rest_in_frame = &entries[entry_idx + 1..];
                if rest_in_frame.iter().any(|(k, _)| k == key)
                    || inner_frames
                        .iter()
                        .any(|frame| frame.as_ref().iter().any(|(k, _)| k == key))
                {
                    continue;
                }
                visitor.visit(key.as_key(), value.as_value())?;
            }
        }
        return Ok(());
    }

    let mut seen = HashSet::with_capacity(total_entries);
    let mut visible = Vec::with_capacity(total_entries);
    for frame in frames.iter().rev() {
        for (key, value) in frame.as_ref().iter().rev() {
            if seen.insert(key.as_str()) {
                visible.push((key, value));
            }
        }
    }
    for (key, value) in visible.into_iter().rev() {
        visitor.visit(key.as_key(), value.as_value())?;
    }
    Ok(())
}
