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

use crate::Logger;
use crate::append::Append;
use crate::diagnostic::Diagnostic;
use crate::error::ErrorSink;
use crate::error::StderrErrorSink;
use crate::filter::Filter;

/// Creates an empty [`LoggerBuilder`] for configuring a logging pipeline.
pub fn builder() -> LoggerBuilder {
    LoggerBuilder::new()
}

/// A builder for a [`Logger`] with pipeline-wide filters and diagnostic sources.
///
/// Filters apply to all appenders. Filters, diagnostics, and appenders each preserve
/// their registration order.
///
/// # Examples
///
/// ```
/// use logforth_core::LoggerBuilder;
/// use logforth_core::append::Stdout;
/// use logforth_core::filter::LevelFilter;
/// use logforth_core::record::Level;
///
/// let logger = LoggerBuilder::new()
///     .filter(LevelFilter::MoreSevereEqual(Level::Info))
///     .append(Stdout::new())
///     .build();
/// assert!(!logger.enabled(Level::Debug));
/// ```
#[must_use = "call `build` to construct a logger instance"]
#[derive(Debug)]
pub struct LoggerBuilder {
    filters: Vec<Box<dyn Filter>>,
    diagnostics: Vec<Arc<dyn Diagnostic>>,
    appends: Vec<Box<dyn Append>>,
    error_sink: Box<dyn ErrorSink>,
}

impl Default for LoggerBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl LoggerBuilder {
    /// Creates an empty pipeline builder with [`StderrErrorSink`] as the error sink.
    pub fn new() -> Self {
        Self {
            filters: vec![],
            diagnostics: vec![],
            appends: vec![],
            error_sink: Box::new(StderrErrorSink::new()),
        }
    }

    /// Adds a filter at the end of the pipeline's filter chain.
    pub fn filter(mut self, filter: impl Filter) -> Self {
        self.filters.push(Box::new(filter));
        self
    }

    /// Registers a diagnostic source visible to all pipeline filters and appenders.
    pub fn diagnostic(mut self, diagnostic: impl Diagnostic + 'static) -> Self {
        self.diagnostics.push(Arc::new(diagnostic));
        self
    }

    /// Registers an appender to receive records accepted by the pipeline at its enabled levels.
    pub fn append(mut self, append: impl Append) -> Self {
        self.appends.push(Box::new(append));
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
            self.diagnostics,
            self.appends,
            self.error_sink,
        )
    }
}
