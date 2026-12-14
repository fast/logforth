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
use alloc::vec::Vec;

use crate::append::Append;
use crate::clock::Clock;
#[cfg(feature = "std")]
use crate::clock::SystemClock;
#[cfg(not(feature = "std"))]
use crate::clock::ZeroClock;
use crate::context::Context;
use crate::context::ContextFields;
use crate::error::Error;
use crate::error::ErrorSink;
use crate::filter::Filter;
use crate::filter::eval_filter_chain;
use crate::filter::filter_chain_mask;
use crate::kv;
use crate::record::LevelMask;
use crate::record::Record;

/// A lightweight handle to a shared logging pipeline.
///
/// Clones share the pipeline and context. Derive a handle with additional context using
/// [`Self::with_fields`] or [`Self::with_context`].
#[derive(Debug, Clone, Default)]
pub struct Logger {
    state: Option<Arc<LoggerState>>,
}

#[derive(Debug)]
struct LoggerState {
    level_mask: LevelMask,
    pipeline: Arc<Pipeline>,
    contexts: Vec<Arc<dyn Context>>,
}

#[derive(Debug)]
struct AppendEntry {
    level_mask: LevelMask,
    append: Box<dyn Append>,
}

#[derive(Debug)]
struct Pipeline {
    filters: Vec<Box<dyn Filter>>,
    appends: Vec<AppendEntry>,
    error_sink: Box<dyn ErrorSink>,
    clock: Option<Box<dyn Clock>>,
}

impl Pipeline {
    fn log(&self, record: &Record, ctx: &dyn Context) {
        if !eval_filter_chain(&self.filters, record, ctx) {
            return;
        }
        for entry in &self.appends {
            if !entry.level_mask.contains(record.level()) {
                continue;
            }
            if let Err(err) = entry.append.append(record, ctx) {
                let err = Error::new("failed to append record").with_source(err);
                self.error_sink.sink(&err);
            }
        }
    }
}

impl Logger {
    /// Creates a zero-allocation no-op [`Logger`] that discards all records.
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_core::Logger;
    /// use logforth_core::record::RecordBuilder;
    ///
    /// const NOOP: Logger = Logger::noop();
    /// NOOP.log(
    ///     &RecordBuilder::new(NOOP.clock().now())
    ///         .message(format_args!("ignored"))
    ///         .build(),
    /// );
    /// ```
    pub const fn noop() -> Self {
        Self { state: None }
    }

    pub(crate) fn new(
        filters: Vec<Box<dyn Filter>>,
        contexts: Vec<Arc<dyn Context>>,
        appends: Vec<Box<dyn Append>>,
        error_sink: Box<dyn ErrorSink>,
        clock: Option<Box<dyn Clock>>,
    ) -> Self {
        if appends.is_empty() {
            return Self::noop();
        }

        let mut entries = Vec::with_capacity(appends.len());
        let mut appends_mask = LevelMask::EMPTY;
        for append in appends {
            let level_mask = append.level_mask();
            if level_mask.is_empty() {
                continue;
            }
            appends_mask |= level_mask;
            entries.push(AppendEntry { level_mask, append });
        }

        let level_mask = filter_chain_mask(&filters).intersection(appends_mask);
        if entries.is_empty() || level_mask.is_empty() {
            return Self::noop();
        }

        let pipeline = Pipeline {
            filters,
            appends: entries,
            error_sink,
            clock,
        };
        Self {
            state: Some(Arc::new(LoggerState {
                level_mask,
                pipeline: Arc::new(pipeline),
                contexts,
            })),
        }
    }

    /// Returns the clock used by native logging macros.
    ///
    /// No-op loggers use the default clock, which reads system time with `std` and
    /// returns the Unix epoch otherwise.
    pub fn clock(&self) -> &dyn Clock {
        if let Some(clock) = self
            .state
            .as_ref()
            .and_then(|state| state.pipeline.clock.as_deref())
        {
            return clock;
        }

        #[cfg(feature = "std")]
        {
            static SYSTEM_CLOCK: SystemClock = SystemClock::new();
            &SYSTEM_CLOCK
        }
        #[cfg(not(feature = "std"))]
        {
            static ZERO_CLOCK: ZeroClock = ZeroClock::new();
            &ZERO_CLOCK
        }
    }

    /// Returns the set of levels at which the pipeline may deliver records to an appender.
    #[inline]
    pub fn level_mask(&self) -> LevelMask {
        self.state
            .as_deref()
            .map_or(LevelMask::EMPTY, |state| state.level_mask)
    }

    /// Delivers accepted records to eligible appenders in registration order.
    ///
    /// Each append failure is forwarded to the logger's [`ErrorSink`]. Remaining appenders
    /// still receive the record.
    pub fn log(&self, record: &Record) {
        let Some(state) = self.state.as_deref() else {
            return;
        };
        if !state.level_mask.contains(record.level()) {
            return;
        }
        state.pipeline.log(record, &state.contexts);
    }

    /// Derives a handle that visits `context` after all inherited context sources.
    ///
    /// Both filters and appenders receive the derived context. Deriving from [`Self::noop`]
    /// returns another no-op logger without allocating.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[cfg(feature = "std")]
    /// # {
    /// use logforth_core::LoggerBuilder;
    /// use logforth_core::append::Stdout;
    /// use logforth_core::context::ThreadLocalContext;
    ///
    /// let logger = LoggerBuilder::new().append(Stdout::new()).build();
    /// let scoped = logger.with_context(ThreadLocalContext::new());
    /// let _scope = ThreadLocalContext::scope([("request_id", "req-42")]);
    /// logforth_core::info!(scoped, "request started");
    /// # }
    /// ```
    #[must_use = "use the returned logger to emit records with the additional context"]
    pub fn with_context(&self, context: impl Context + 'static) -> Self {
        let Some(state) = self.state.as_deref() else {
            return Self::noop();
        };
        let mut contexts = Vec::with_capacity(state.contexts.len() + 1);
        contexts.extend(state.contexts.iter().cloned());
        contexts.push(Arc::new(context));
        Self {
            state: Some(Arc::new(LoggerState {
                level_mask: state.level_mask,
                pipeline: Arc::clone(&state.pipeline),
                contexts,
            })),
        }
    }

    /// Derives a handle with additional owned context fields supplied by [`ContextFields`].
    ///
    /// Empty input returns a clone of this handle. A no-op logger skips iteration altogether.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[cfg(feature = "std")]
    /// # {
    /// use logforth_core::LoggerBuilder;
    /// use logforth_core::append::Stdout;
    ///
    /// let logger = LoggerBuilder::new().append(Stdout::new()).build();
    /// let request = logger.with_fields([("request_id", "req-42")]);
    /// logforth_core::info!(request, "request started");
    /// # }
    /// ```
    #[must_use = "use the returned logger to emit records with the additional fields"]
    pub fn with_fields<K, V, I>(&self, kvs: I) -> Self
    where
        K: Into<kv::KeyOwned>,
        V: Into<kv::ValueOwned>,
        I: IntoIterator<Item = (K, V)>,
    {
        if self.state.is_none() {
            return Self::noop();
        }
        let fields = ContextFields::new(kvs);
        if fields.is_empty() {
            return self.clone();
        }
        self.with_context(fields)
    }
}
