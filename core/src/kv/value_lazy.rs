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

use std::fmt;
use std::ops::Deref;
use std::sync::LazyLock;

use crate::kv::LogValue;
use crate::kv::Value;
use crate::kv::ValueOwned;

/// A log value whose first dereference or display computes a snapshot shared across dispatches.
///
/// Display formats the snapshot through its [`ValueView`][crate::kv::ValueView]. Debug formatting
/// does not invoke the initializer. With a `Send` initializer, the value implements [`LogValue`]
/// for structured fields.
///
/// Appenders that eagerly snapshot accepted records on the calling thread, such as async appenders
/// using [`Record::to_owned`][crate::record::Record::to_owned], evaluate the value on that thread.
/// Accessing the same instance from its own initializer through dereference or display may deadlock
/// or panic.
///
/// # Panics
///
/// If the initializer panics, the instance is poisoned and subsequent dereferences or displays
/// panic.
pub struct ValueLazy<F = fn() -> ValueOwned>(LazyLock<ValueOwned, F>);

impl<F: FnOnce() -> ValueOwned> ValueLazy<F> {
    /// Creates a value that runs `init` on its first dereference or display.
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_core::kv::ValueLazy;
    /// use logforth_core::kv::ValueOwned;
    ///
    /// static ATTEMPTS: ValueLazy = ValueLazy::new(|| ValueOwned::from(3_u64));
    /// assert_eq!(ATTEMPTS.view().to_u64(), Some(3));
    /// ```
    pub const fn new(init: F) -> Self {
        Self(LazyLock::new(init))
    }
}

/// Defers computing a structured field or message argument until its first dereference or display.
///
/// The result is converted into a [`ValueOwned`] snapshot. Dynamic strings must be owned
/// (for example, with `.to_string()`) because the snapshot is `'static`.
///
/// # Examples
///
/// ```
/// use logforth_core::kv;
///
/// let elapsed = kv::lazy(|| 42_u64);
/// assert_eq!(format!("{elapsed} ms"), "42 ms");
/// ```
pub const fn lazy<T, F>(init: F) -> ValueLazy<impl FnOnce() -> ValueOwned>
where
    F: FnOnce() -> T,
    T: Into<ValueOwned>,
{
    ValueLazy::new(move || init().into())
}

impl<F: FnOnce() -> ValueOwned> Deref for ValueLazy<F> {
    type Target = ValueOwned;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<F> fmt::Debug for ValueLazy<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ValueLazy").field(&self.0).finish()
    }
}

impl<F: FnOnce() -> ValueOwned> fmt::Display for ValueLazy<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.view(), f)
    }
}

impl<F: FnOnce() -> ValueOwned + Send> LogValue for ValueLazy<F> {
    fn log_value(&self) -> Value<'_> {
        Value::lazy_owned(self)
    }
}
