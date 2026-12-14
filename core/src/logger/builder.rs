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
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

use crate::Logger;
use crate::append::Append;
use crate::clock::Clock;
use crate::context::Context;
use crate::context::ContextFields;
use crate::error::BlackHoleErrorSink;
use crate::error::ErrorSink;
use crate::filter::Filter;
use crate::kv::KeyOwned;
use crate::kv::ValueOwned;

/// Creates an empty [`LoggerBuilder`] for configuring a logging pipeline.
pub fn builder() -> LoggerBuilder {
    LoggerBuilder::new()
}

/// A builder for a [`Logger`] with pipeline-wide filters and context sources.
///
/// Filters apply to all appenders. Filters, contexts, and appenders each preserve their
/// registration order.
///
/// # Examples
///
/// ```
/// # #[cfg(feature = "std")]
/// # {
/// use logforth_core::LoggerBuilder;
/// use logforth_core::append::Stdout;
/// use logforth_core::filter::LevelFilter;
/// use logforth_core::record::Level;
///
/// let logger = LoggerBuilder::new()
///     .filter(LevelFilter::MoreSevereEqual(Level::Info))
///     .append(Stdout::new())
///     .build();
/// assert!(!logger.level_mask().contains(Level::Debug));
/// # }
/// ```
#[must_use = "call `build` to construct a logger instance"]
#[derive(Debug)]
pub struct LoggerBuilder {
    filters: Vec<Box<dyn Filter>>,
    contexts: Vec<Arc<dyn Context>>,
    appends: Vec<Box<dyn Append>>,
    error_sink: Box<dyn ErrorSink>,
    clock: Option<Box<dyn Clock>>,
}

impl Default for LoggerBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl LoggerBuilder {
    /// Creates an empty pipeline builder with [`BlackHoleErrorSink`] as the error sink.
    pub fn new() -> Self {
        Self {
            filters: vec![],
            contexts: vec![],
            appends: vec![],
            error_sink: Box::new(BlackHoleErrorSink::new()),
            clock: None,
        }
    }

    /// Adds a filter at the end of the pipeline's filter chain.
    pub fn filter(mut self, filter: impl Filter) -> Self {
        self.filters.push(Box::new(filter));
        self
    }

    /// Registers a context source visible to all pipeline filters and appenders.
    pub fn context(mut self, context: impl Context + 'static) -> Self {
        self.contexts.push(Arc::new(context));
        self
    }

    /// Registers owned context fields visible to all pipeline filters and appenders.
    ///
    /// Empty input is a no-op and does not allocate a context source.
    pub fn fields<K, V, I>(self, kvs: I) -> Self
    where
        K: Into<KeyOwned>,
        V: Into<ValueOwned>,
        I: IntoIterator<Item = (K, V)>,
    {
        let fields = ContextFields::new(kvs);
        if fields.is_empty() {
            return self;
        }
        self.context(fields)
    }

    /// Registers an appender to receive records accepted by the pipeline at its enabled levels.
    pub fn append(mut self, append: impl Append) -> Self {
        self.appends.push(Box::new(append));
        self
    }

    /// Sets the clock used by native logging macros.
    ///
    /// Defaults to the system clock with `std` and the Unix epoch otherwise.
    pub fn clock(mut self, clock: impl Clock) -> Self {
        self.clock = Some(Box::new(clock));
        self
    }

    /// Sets the [`ErrorSink`] for append failures.
    pub fn error_sink(mut self, error_sink: impl ErrorSink) -> Self {
        self.error_sink = Box::new(error_sink);
        self
    }

    /// Builds the logger, returning [`Logger::noop`] when no appenders are registered or no levels
    /// are enabled.
    pub fn build(self) -> Logger {
        Logger::new(
            self.filters,
            self.contexts,
            self.appends,
            self.error_sink,
            self.clock,
        )
    }
}
