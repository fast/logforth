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

use std::sync::Arc;

use crate::append::Append;
use crate::diagnostic::Diagnostic;
use crate::diagnostic::StaticDiagnostic;
use crate::error::Error;
use crate::error::ErrorSink;
use crate::filter::Filter;
use crate::filter::eval_filter_chain;
use crate::filter::filter_chain_mask;
use crate::kv;
use crate::record::Level;
use crate::record::LevelMask;
use crate::record::Record;

/// A lightweight handle to a shared logging pipeline.
///
/// Clones share the pipeline and diagnostic context. Derive a handle with additional
/// context using [`Self::with_fields`] or [`Self::with_diagnostic`].
#[derive(Debug, Clone, Default)]
pub struct Logger {
    state: Option<Arc<LoggerState>>,
}

#[derive(Debug)]
struct LoggerState {
    level_mask: LevelMask,
    pipeline: Arc<Pipeline>,
    diagnostics: Box<[Arc<dyn Diagnostic>]>,
}

#[derive(Debug)]
struct AppendEntry {
    level_mask: LevelMask,
    append: Box<dyn Append>,
}

#[derive(Debug)]
struct Pipeline {
    filters: Box<[Box<dyn Filter>]>,
    appends: Box<[AppendEntry]>,
    error_sink: Box<dyn ErrorSink>,
}

impl Pipeline {
    fn log(&self, record: &Record, diags: &dyn Diagnostic) {
        if !eval_filter_chain(&self.filters, record, diags) {
            return;
        }
        for entry in &self.appends {
            if !entry.level_mask.contains(record.level()) {
                continue;
            }
            if let Err(err) = entry.append.append(record, diags) {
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
    ///     &RecordBuilder::new()
    ///         .payload(format_args!("ignored"))
    ///         .build(),
    /// );
    /// ```
    pub const fn noop() -> Self {
        Self { state: None }
    }

    pub(crate) fn new(
        filters: Vec<Box<dyn Filter>>,
        diagnostics: Vec<Arc<dyn Diagnostic>>,
        appends: Vec<Box<dyn Append>>,
        error_sink: Box<dyn ErrorSink>,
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
            filters: filters.into_boxed_slice(),
            appends: entries.into_boxed_slice(),
            error_sink,
        };
        Self {
            state: Some(Arc::new(LoggerState {
                level_mask,
                pipeline: Arc::new(pipeline),
                diagnostics: diagnostics.into_boxed_slice(),
            })),
        }
    }

    /// Returns whether the pipeline may deliver a record at `level` to any appender.
    pub fn enabled(&self, level: Level) -> bool {
        self.state
            .as_deref()
            .is_some_and(|state| state.level_mask.contains(level))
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
        state.pipeline.log(record, &state.diagnostics);
    }

    /// Derives a handle that visits `diagnostic` after all context inherited from this handle.
    ///
    /// Both filters and appenders receive the derived context. Deriving from [`Self::noop`]
    /// returns another no-op logger without allocating.
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_core::append::Stdout;
    /// use logforth_core::diagnostic::ThreadLocalDiagnostic;
    ///
    /// let logger = logforth_core::builder().append(Stdout::new()).build();
    /// let scoped = logger.with_diagnostic(ThreadLocalDiagnostic::default());
    /// let _scope = ThreadLocalDiagnostic::scope([("request_id", "req-42")]);
    /// logforth_core::info!(scoped, "request started");
    /// ```
    #[must_use = "use the returned logger to emit records with the additional diagnostic"]
    pub fn with_diagnostic(&self, diagnostic: impl Diagnostic + 'static) -> Self {
        let Some(state) = self.state.as_deref() else {
            return Self::noop();
        };
        let mut diagnostics = Vec::with_capacity(state.diagnostics.len() + 1);
        diagnostics.extend(state.diagnostics.iter().cloned());
        diagnostics.push(Arc::new(diagnostic));
        Self {
            state: Some(Arc::new(LoggerState {
                level_mask: state.level_mask,
                pipeline: Arc::clone(&state.pipeline),
                diagnostics: diagnostics.into_boxed_slice(),
            })),
        }
    }

    /// Derives a handle with additional owned fields supplied by a [`StaticDiagnostic`].
    ///
    /// Empty input returns a clone of this handle. A no-op logger skips iteration altogether.
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_core::append::Stdout;
    ///
    /// let logger = logforth_core::builder().append(Stdout::new()).build();
    /// let request = logger.with_fields([("request_id", "req-42")]);
    /// logforth_core::info!(request, "request started");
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
        let diagnostic = StaticDiagnostic::new(kvs);
        if diagnostic.is_empty() {
            return self.clone();
        }
        self.with_diagnostic(diagnostic)
    }
}
