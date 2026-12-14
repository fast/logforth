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

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use crate::append::Append;
use crate::context::Context;
use crate::error::Error;
use crate::layout::Layout;
use crate::layout::PlainTextLayout;
use crate::record::Record;

/// An appender that writes formatted log records through Rust's standard printing macros
/// (defaulting to `eprintln!`) so Rust's test harness can capture them.
///
/// Under `cargo test`, output is buffered per test and suppressed unless a test fails or
/// `--nocapture` / `--show-output` is passed. Non-UTF-8 bytes produced by the configured [`Layout`]
/// are replaced lossily before printing.
///
/// # Panics
///
/// Outside test capture, writing panics if the underlying print macro fails. The failure
/// bypasses the configured [`ErrorSink`][crate::error::ErrorSink].
///
/// # Examples
///
/// ```
/// use logforth_core::append::Testing;
///
/// let test_appender = Testing::default();
/// ```
#[derive(Debug)]
pub struct Testing {
    layout: Box<dyn Layout>,
}

impl Default for Testing {
    fn default() -> Self {
        Self::new()
    }
}

impl Testing {
    /// Creates a new [`Testing`] appender formatted with [`PlainTextLayout`].
    pub fn new() -> Self {
        Self {
            layout: Box::new(PlainTextLayout::new()),
        }
    }

    /// Sets the [`Layout`] used to format records emitted by [`Testing`].
    ///
    /// Defaults to [`PlainTextLayout`].
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_core::append::Testing;
    /// use logforth_core::layout::PlainTextLayout;
    ///
    /// let test_appender = Testing::default().layout(PlainTextLayout::default());
    /// ```
    pub fn layout(mut self, layout: impl Layout) -> Self {
        self.layout = Box::new(layout);
        self
    }
}

impl Append for Testing {
    fn append(&self, record: &Record, ctx: &dyn Context) -> Result<(), Error> {
        let mut bytes = Vec::new();
        self.layout.format(record, ctx, &mut bytes)?;
        std::eprintln!("{}", String::from_utf8_lossy(&bytes));
        Ok(())
    }
}
