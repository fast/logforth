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
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::PoisonError;

use crate::kv::LogValue;
use crate::kv::Value;
use crate::kv::ValueOwned;

/// A lazily initialized, owned log value shared by all readers of the wrapper.
///
/// The first dereference or display computes the value. Subsequent reads reuse it.
/// Debug formatting shows the cached value or `<uninitialized>` without running the closure.
/// With a `Send` initializer, the wrapper also implements [`LogValue`] for structured fields.
///
/// # Panics
///
/// If initialization panics, each subsequent dereference or display also panics.
///
/// # Examples
///
/// ```
/// use logforth_core::kv::ValueLazy;
///
/// let field = ValueLazy::new(|| String::from("ready"));
/// assert_eq!(field.to_string(), "ready");
/// assert_eq!(field.view().to_str(), Some("ready"));
/// ```
pub struct ValueLazy<F> {
    init: Mutex<Option<F>>,
    cache: OnceLock<ValueOwned>,
}

impl<F> ValueLazy<F> {
    /// Creates a value that runs `init` at most once, on first access.
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_core::kv::ValueLazy;
    ///
    /// let attempts = ValueLazy::new(|| 3_u64);
    /// assert_eq!(attempts.view().to_u64(), Some(3));
    /// ```
    pub const fn new<T>(init: F) -> Self
    where
        F: FnOnce() -> T,
        T: Into<ValueOwned>,
    {
        Self {
            init: Mutex::new(Some(init)),
            cache: OnceLock::new(),
        }
    }
}

/// Defers computing a structured field or message argument until its value is needed.
///
/// Each dispatch that reads the value shares the result of the first initialization.
/// See [`ValueLazy`] for behavior if initialization panics.
///
/// # Examples
///
/// ```
/// use logforth_core::kv;
///
/// let elapsed = kv::lazy(|| 42_u64);
/// assert_eq!(format!("{elapsed} ms"), "42 ms");
/// ```
pub const fn lazy<T, F>(init: F) -> ValueLazy<F>
where
    F: FnOnce() -> T,
    T: Into<ValueOwned>,
{
    ValueLazy::new(init)
}

impl<T, F> Deref for ValueLazy<F>
where
    F: FnOnce() -> T,
    T: Into<ValueOwned>,
{
    type Target = ValueOwned;

    fn deref(&self) -> &Self::Target {
        self.cache.get_or_init(|| {
            let init = self
                .init
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
                .expect("ValueLazy instance has previously been poisoned");
            init().into()
        })
    }
}

impl<F> fmt::Debug for ValueLazy<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = f.debug_struct("ValueLazy");
        match self.cache.get() {
            Some(value) => debug.field("value", value),
            None => debug.field("value", &format_args!("<uninitialized>")),
        }
        .finish()
    }
}

impl<T, F> fmt::Display for ValueLazy<F>
where
    F: FnOnce() -> T,
    T: Into<ValueOwned>,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.view(), f)
    }
}

impl<T, F> LogValue for ValueLazy<F>
where
    F: FnOnce() -> T + Send,
    T: Into<ValueOwned>,
{
    fn log_value(&self) -> Value<'_> {
        Value::lazy_owned(self)
    }
}
