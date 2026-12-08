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

//! Filters for selecting or promoting log records within a dispatch branch.
//!
//! Each dispatch evaluates its [`Filter`] chain in registration order:
//! - [`FilterResult::Reject`] drops the record immediately from the current dispatch.
//! - [`FilterResult::Accept`] accepts the record immediately, bypassing remaining filters in the
//!   current dispatch.
//! - [`FilterResult::Neutral`] passes control to the next filter; the dispatch accepts the record
//!   if every filter finishes [`FilterResult::Neutral`].
//!
//! When a dispatch is added, it evaluates [`Filter::filter_level`] across
//! [`Level::ALL`](crate::record::Level::ALL) so [`Logger`](crate::Logger) skips levels no dispatch
//! can accept before a record is built.

use std::fmt;
use std::sync::Arc;

use crate::diagnostic::Diagnostic;
use crate::record::Level;
use crate::record::Record;

/// The decision produced by evaluating a [`Filter`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FilterResult {
    /// Accepts the record immediately and bypasses remaining filters in the current dispatch.
    Accept,
    /// Drops the record immediately from the current dispatch.
    Reject,
    /// Expresses no final decision and passes control to the next filter in the dispatch.
    Neutral,
}

/// A filter applied to log records within a dispatch branch.
pub trait Filter: fmt::Debug + Send + Sync + 'static {
    /// Returns the most permissive result (`Accept > Neutral > Reject`) that [`Self::filter`] may
    /// return for any record at `level`.
    ///
    /// Evaluated per severity level when adding a dispatch so [`Logger`](crate::Logger) skips
    /// disabled levels before a record is built. Narrowing filters that never promote records
    /// return [`FilterResult::Neutral`] (or [`FilterResult::Reject`] for disabled levels); filters
    /// that may dynamically promote records ahead of downstream thresholds return
    /// [`FilterResult::Accept`] for levels they may promote.
    fn filter_level(&self, level: Level) -> FilterResult;

    /// Evaluates whether `record` should be accepted, rejected, or passed to subsequent filters
    /// in the dispatch.
    fn filter(&self, record: &Record, diags: &dyn Diagnostic) -> FilterResult;
}

/// A severity predicate over [`Level`] values.
///
/// Implements [`Filter`] by returning [`FilterResult::Neutral`] when [`LevelFilter::test`]
/// succeeds and [`FilterResult::Reject`] otherwise.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
#[non_exhaustive]
pub enum LevelFilter {
    /// Disables all levels.
    Off,
    /// Enables only the specified level.
    Equal(Level),
    /// Enables every level except the specified level.
    NotEqual(Level),
    /// Enables levels strictly more severe than the specified level.
    MoreSevere(Level),
    /// Enables levels more severe than or equal to the specified level.
    MoreSevereEqual(Level),
    /// Enables levels strictly more verbose than the specified level.
    MoreVerbose(Level),
    /// Enables levels more verbose than or equal to the specified level.
    MoreVerboseEqual(Level),
    /// Enables all levels.
    All,
}

impl LevelFilter {
    /// Returns `true` if `level` satisfies this filter condition.
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_core::filter::LevelFilter;
    /// use logforth_core::record::Level;
    ///
    /// let level_filter = LevelFilter::MoreSevere(Level::Info);
    ///
    /// assert!(!level_filter.test(Level::Trace));
    /// assert!(!level_filter.test(Level::Info));
    /// assert!(level_filter.test(Level::Warn));
    /// assert!(level_filter.test(Level::Error));
    /// ```
    pub const fn test(&self, level: Level) -> bool {
        let level = level as u8;
        match self {
            LevelFilter::Off => false,
            LevelFilter::Equal(l) => level == (*l as u8),
            LevelFilter::NotEqual(l) => level != (*l as u8),
            LevelFilter::MoreSevere(l) => level > (*l as u8),
            LevelFilter::MoreSevereEqual(l) => level >= (*l as u8),
            LevelFilter::MoreVerbose(l) => level < (*l as u8),
            LevelFilter::MoreVerboseEqual(l) => level <= (*l as u8),
            LevelFilter::All => true,
        }
    }
}

impl Filter for LevelFilter {
    fn filter_level(&self, level: Level) -> FilterResult {
        if self.test(level) {
            FilterResult::Neutral
        } else {
            FilterResult::Reject
        }
    }

    fn filter(&self, record: &Record, _: &dyn Diagnostic) -> FilterResult {
        self.filter_level(record.level())
    }
}

impl<T: Filter + ?Sized> Filter for Box<T> {
    fn filter_level(&self, level: Level) -> FilterResult {
        (**self).filter_level(level)
    }

    fn filter(&self, record: &Record, diags: &dyn Diagnostic) -> FilterResult {
        (**self).filter(record, diags)
    }
}

impl<T: Filter + ?Sized> Filter for Arc<T> {
    fn filter_level(&self, level: Level) -> FilterResult {
        (**self).filter_level(level)
    }

    fn filter(&self, record: &Record, diags: &dyn Diagnostic) -> FilterResult {
        (**self).filter(record, diags)
    }
}

impl<T: Filter + ?Sized> Filter for &'static T {
    fn filter_level(&self, level: Level) -> FilterResult {
        (**self).filter_level(level)
    }

    fn filter(&self, record: &Record, diags: &dyn Diagnostic) -> FilterResult {
        (**self).filter(record, diags)
    }
}
