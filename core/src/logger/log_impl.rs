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

use std::borrow::Cow;
use std::sync::Arc;

use crate::Append;
use crate::Diagnostic;
use crate::Error;
use crate::ErrorSink;
use crate::Filter;
use crate::filter::FilterResult;
use crate::record::Level;
use crate::record::LevelFilter;
use crate::record::Record;

const fn level_bit(level: Level) -> u32 {
    1u32 << (level as u8 - 1)
}

fn dispatch_accepts_level(filters: &[Box<dyn Filter>], level: Level) -> bool {
    for filter in filters {
        match filter.filter_level(level) {
            FilterResult::Reject => return false,
            FilterResult::Accept => return true,
            FilterResult::Neutral => {}
        }
    }
    true
}

/// A lightweight handle to a shared logging pipeline.
///
/// Cloning a `Logger` increments an internal reference count without duplicating dispatches or
/// appenders. Use [`Logger::noop`] (or [`Logger::default`]) for a zero-allocation logger that
/// discards all records.
#[derive(Debug, Clone, Default)]
pub struct Logger {
    state: Option<Arc<LoggerState>>,
}

#[derive(Debug)]
struct LoggerState {
    level_mask: u32,
    name: Option<Cow<'static, str>>,
    pipeline: Arc<Pipeline>,
}

#[derive(Debug)]
struct Pipeline {
    dispatches: Vec<Dispatch>,
    error_sink: Box<dyn ErrorSink>,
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

    pub(crate) fn new(dispatches: Vec<Dispatch>, error_sink: Box<dyn ErrorSink>) -> Self {
        if dispatches.is_empty() {
            Self::noop()
        } else {
            let mut level_mask = 0u32;
            for dispatch in &dispatches {
                level_mask |= dispatch.level_mask;
            }
            Self {
                state: Some(Arc::new(LoggerState {
                    level_mask,
                    name: None,
                    pipeline: Arc::new(Pipeline {
                        dispatches,
                        error_sink,
                    }),
                })),
            }
        }
    }

    /// Returns the logical name of this handle, or `None` for an unnamed or no-op logger.
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_core::Logger;
    ///
    /// assert_eq!(Logger::noop().name(), None);
    /// ```
    pub fn name(&self) -> Option<&str> {
        self.state.as_ref()?.name.as_deref()
    }

    /// Derives a child logger sharing this pipeline, joining name segments with `::`.
    ///
    /// An empty segment preserves the current name. A no-op logger stays unnamed.
    /// Derive named handles once during subsystem setup. They supply [`Record::logger_name`]
    /// only for records without an explicit name. Filters such as `RustLogFilter` match that name
    /// in preference to [`Record::module_path`]. Use an unnamed global `LogBridge` root for
    /// per-crate directives such as `hyper=warn` to match default `log` targets.
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_core::append::Stderr;
    /// use logforth_core::builder;
    ///
    /// let root = builder().dispatch(|d| d.append(Stderr::new())).build();
    /// assert_eq!(root.named("db").named("wal").name(), Some("db::wal"));
    /// ```
    pub fn named(&self, name: impl Into<Cow<'static, str>>) -> Self {
        let Some(state) = self.state.as_deref() else {
            return Self::noop();
        };
        let segment = name.into();
        if segment.is_empty() {
            return self.clone();
        }
        let name = match &state.name {
            Some(existing) => Cow::Owned(format!("{existing}::{segment}")),
            None => segment,
        };
        Self {
            state: Some(Arc::new(LoggerState {
                level_mask: state.level_mask,
                name: Some(name),
                pipeline: state.pipeline.clone(),
            })),
        }
    }

    /// Derives a handle with the same name and pipeline, restricted to levels matching `filter`.
    ///
    /// The filter can only narrow the levels enabled by this handle and its dispatch branches.
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_core::append::Stderr;
    /// use logforth_core::builder;
    /// use logforth_core::record::Level;
    /// use logforth_core::record::LevelFilter;
    ///
    /// let root = builder().dispatch(|d| d.append(Stderr::new())).build();
    /// let errors = root.with_level_filter(LevelFilter::MoreSevereEqual(Level::Error));
    /// assert!(!errors.enabled(Level::Info));
    /// assert!(root.enabled(Level::Info));
    /// ```
    pub fn with_level_filter(&self, filter: LevelFilter) -> Self {
        let Some(state) = self.state.as_deref() else {
            return Self::noop();
        };
        let mut filter_mask = 0;
        for level in Level::ALL {
            if filter.test(level) {
                filter_mask |= level_bit(level);
            }
        }
        let level_mask = state.level_mask & filter_mask;
        if level_mask == state.level_mask {
            return self.clone();
        }
        Self {
            state: Some(Arc::new(LoggerState {
                level_mask,
                name: state.name.clone(),
                pipeline: state.pipeline.clone(),
            })),
        }
    }

    /// Returns `true` if this handle enables `level` and a dispatch branch may accept it.
    pub fn enabled(&self, level: Level) -> bool {
        self.state
            .as_deref()
            .is_some_and(|state| (state.level_mask & level_bit(level)) != 0)
    }

    /// Dispatches `record` across all configured branches in registration order.
    ///
    /// If an appender returns an [`Error`], the error is forwarded to the logger's [`ErrorSink`]
    /// and remaining appenders still run.
    pub fn log(&self, record: &Record) {
        let Some(state) = self.state.as_deref() else {
            return;
        };
        if (state.level_mask & level_bit(record.level())) == 0 {
            return;
        }
        let labeled;
        let record = if record.logger_name().is_none()
            && let Some(name) = &state.name
        {
            let builder = record.to_builder();
            labeled = match name {
                Cow::Borrowed(s) => builder.logger_name_static(s),
                Cow::Owned(s) => builder.logger_name(Some(s.as_str())),
            }
            .build();
            &labeled
        } else {
            record
        };
        for dispatch in &state.pipeline.dispatches {
            dispatch.log(record, &*state.pipeline.error_sink);
        }
    }

    /// Flushes all appenders across all configured branches in registration order.
    ///
    /// Any flush failure is reported to the active [`ErrorSink`] while continuing to flush
    /// remaining appenders.
    pub fn flush(&self) {
        let Some(state) = self.state.as_deref() else {
            return;
        };
        for dispatch in &state.pipeline.dispatches {
            dispatch.flush(&*state.pipeline.error_sink);
        }
    }
}

/// A grouped set of filters, diagnostics, and appenders.
#[derive(Debug)]
pub struct Dispatch {
    level_mask: u32,
    filters: Vec<Box<dyn Filter>>,
    diagnostics: Vec<Box<dyn Diagnostic>>,
    appends: Vec<Box<dyn Append>>,
}

impl Dispatch {
    pub fn new(
        filters: Vec<Box<dyn Filter>>,
        diagnostics: Vec<Box<dyn Diagnostic>>,
        appends: Vec<Box<dyn Append>>,
    ) -> Self {
        debug_assert!(
            !appends.is_empty(),
            "A Dispatch must have at least one appender"
        );

        let mut level_mask = 0u32;
        for level in Level::ALL {
            if dispatch_accepts_level(&filters, level) {
                level_mask |= level_bit(level);
            }
        }

        Self {
            level_mask,
            filters,
            diagnostics,
            appends,
        }
    }

    fn log(&self, record: &Record, error_sink: &dyn ErrorSink) {
        if (self.level_mask & level_bit(record.level())) == 0 {
            return;
        }

        let diagnostics = &self.diagnostics;
        for filter in &self.filters {
            match filter.filter(record, diagnostics) {
                FilterResult::Reject => return,
                FilterResult::Accept => break,
                FilterResult::Neutral => {}
            }
        }

        for append in &self.appends {
            if let Err(err) = append.append(record, diagnostics) {
                let err = Error::new("failed to append record").with_source(err);
                error_sink.sink(&err);
            }
        }
    }

    fn flush(&self, error_sink: &dyn ErrorSink) {
        for append in &self.appends {
            if let Err(err) = append.flush() {
                let err = Error::new("failed to flush appender").with_source(err);
                error_sink.sink(&err);
            }
        }
    }
}
