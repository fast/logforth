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

//! Filters for selecting or promoting log records in a pipeline or a
//! [`Filtered`](crate::append::Filtered) appender.
//!
//! Each chain evaluates its filters in registration order until one accepts or rejects the record.
//! An empty chain or a chain of neutral decisions accepts the record. Pipelines and filtered
//! appenders also evaluate [`Filter::level_hint`] across [`Level::ALL`] during configuration
//! to skip disabled levels before a record is built.

use std::fmt;
use std::sync::Arc;

use crate::context::Context;
use crate::record::Level;
use crate::record::LevelMask;
use crate::record::Record;

/// The decision produced by evaluating a [`Filter`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FilterResult {
    /// Accepts the record immediately and bypasses remaining filters in the current chain.
    Accept,
    /// Drops the record immediately from the current chain.
    Reject,
    /// Expresses no final decision and passes control to the next filter in the chain.
    Neutral,
}

/// An upper bound on [`Filter::filter`] decisions at a given level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LevelHint {
    /// The filter always returns [`FilterResult::Reject`].
    AlwaysReject,
    /// The filter returns only [`FilterResult::Neutral`] or [`FilterResult::Reject`].
    MayDefer,
    /// The filter may return any decision, including [`FilterResult::Accept`].
    MayAccept,
}

/// A filter applied to log records in a pipeline or a
/// [`Filtered`](crate::append::Filtered) appender.
pub trait Filter: fmt::Debug + Send + Sync + 'static {
    /// Returns an upper bound on [`Filter::filter`] for every record at `level` over the filter's
    /// registered lifetime.
    ///
    /// The chain caches this hint at build time to skip disabled levels before constructing
    /// records. Dynamic implementations may return a stricter decision at runtime, but cannot
    /// widen beyond the cached hint.
    fn level_hint(&self, level: Level) -> LevelHint;

    /// Evaluates whether `record` should be accepted, rejected, or passed to subsequent filters
    /// in the chain.
    fn filter(&self, record: &Record, ctx: &dyn Context) -> FilterResult;
}

pub(crate) fn filter_chain_accepts_level(filters: &[Box<dyn Filter>], level: Level) -> bool {
    for filter in filters {
        match filter.level_hint(level) {
            LevelHint::AlwaysReject => return false,
            LevelHint::MayAccept => return true,
            LevelHint::MayDefer => {}
        }
    }
    true
}

pub(crate) fn filter_chain_mask(filters: &[Box<dyn Filter>]) -> LevelMask {
    let mut mask = LevelMask::EMPTY;
    for level in Level::ALL {
        if filter_chain_accepts_level(filters, level) {
            mask = mask.with(level);
        }
    }
    mask
}

pub(crate) fn eval_filter_chain(
    filters: &[Box<dyn Filter>],
    record: &Record,
    ctx: &dyn Context,
) -> bool {
    for filter in filters {
        match filter.filter(record, ctx) {
            FilterResult::Reject => return false,
            FilterResult::Accept => return true,
            FilterResult::Neutral => {}
        }
    }
    true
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
    /// Returns the set of levels that satisfy this filter's [predicate][Self::test].
    pub const fn level_mask(&self) -> LevelMask {
        match self {
            Self::Off => LevelMask::EMPTY,
            Self::All => LevelMask::ALL,
            Self::Equal(l) => LevelMask::from_level(*l),
            Self::NotEqual(l) => {
                LevelMask::from_bits(LevelMask::ALL.bits() & !LevelMask::from_level(*l).bits())
            }
            Self::MoreSevere(l) => {
                LevelMask::from_bits(LevelMask::ALL.bits() & !((1u32 << (*l as u8)) - 1))
            }
            Self::MoreSevereEqual(l) => {
                LevelMask::from_bits(LevelMask::ALL.bits() & !((1u32 << (*l as u8 - 1)) - 1))
            }
            Self::MoreVerbose(l) => LevelMask::from_bits((1u32 << (*l as u8 - 1)) - 1),
            Self::MoreVerboseEqual(l) => LevelMask::from_bits((1u32 << (*l as u8)) - 1),
        }
    }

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
    fn level_hint(&self, level: Level) -> LevelHint {
        if self.test(level) {
            LevelHint::MayDefer
        } else {
            LevelHint::AlwaysReject
        }
    }

    fn filter(&self, record: &Record, _: &dyn Context) -> FilterResult {
        if self.test(record.level()) {
            FilterResult::Neutral
        } else {
            FilterResult::Reject
        }
    }
}

impl<T: Filter + ?Sized> Filter for Box<T> {
    fn level_hint(&self, level: Level) -> LevelHint {
        (**self).level_hint(level)
    }

    fn filter(&self, record: &Record, ctx: &dyn Context) -> FilterResult {
        (**self).filter(record, ctx)
    }
}

impl<T: Filter + ?Sized> Filter for Arc<T> {
    fn level_hint(&self, level: Level) -> LevelHint {
        (**self).level_hint(level)
    }

    fn filter(&self, record: &Record, ctx: &dyn Context) -> FilterResult {
        (**self).filter(record, ctx)
    }
}

impl<T: Filter + ?Sized> Filter for &'static T {
    fn level_hint(&self, level: Level) -> LevelHint {
        (**self).level_hint(level)
    }

    fn filter(&self, record: &Record, ctx: &dyn Context) -> FilterResult {
        (**self).filter(record, ctx)
    }
}
