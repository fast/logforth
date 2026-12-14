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
use alloc::vec;
use alloc::vec::Vec;

use crate::append::Append;
use crate::context::Context;
use crate::error::Error;
use crate::filter::Filter;
use crate::filter::eval_filter_chain;
use crate::filter::filter_chain_mask;
use crate::record::LevelMask;
use crate::record::Record;

/// A combinator that forwards records accepted by its ordered filter chain.
///
/// The first accept or reject decision ends the chain. If all filters are neutral,
/// the record passes to the wrapped appender.
///
/// # Examples
///
/// Select warnings and more severe records for one appender:
///
/// ```
/// # #[cfg(feature = "std")]
/// # {
/// use logforth_core::LoggerBuilder;
/// use logforth_core::append::Filtered;
/// use logforth_core::append::Stderr;
/// use logforth_core::filter::LevelFilter;
/// use logforth_core::record::Level;
///
/// let warnings = Filtered::new(Stderr::new()).filter(LevelFilter::MoreSevereEqual(Level::Warn));
/// let logger = LoggerBuilder::new().append(warnings).build();
/// assert!(!logger.level_mask().contains(Level::Info));
/// # }
/// ```
///
/// Combine two thresholds to select a range of levels:
///
/// ```
/// # #[cfg(feature = "std")]
/// # {
/// use logforth_core::LoggerBuilder;
/// use logforth_core::append::Filtered;
/// use logforth_core::append::Stdout;
/// use logforth_core::filter::LevelFilter;
/// use logforth_core::record::Level;
///
/// let appender = Filtered::new(Stdout::new())
///     .filter(LevelFilter::MoreSevereEqual(Level::Info))
///     .filter(LevelFilter::MoreVerbose(Level::Error));
/// let logger = LoggerBuilder::new().append(appender).build();
/// assert!(logger.level_mask().contains(Level::Warn));
/// assert!(!logger.level_mask().contains(Level::Error));
/// # }
/// ```
#[derive(Debug)]
pub struct Filtered {
    level_mask: LevelMask,
    filters: Vec<Box<dyn Filter>>,
    append: Box<dyn Append>,
}

impl Filtered {
    /// Wraps an appender with an empty filter chain.
    pub fn new(append: impl Append) -> Self {
        Self {
            level_mask: append.level_mask(),
            filters: vec![],
            append: Box::new(append),
        }
    }

    /// Adds a filter at the end of the chain.
    pub fn filter(mut self, filter: impl Filter) -> Self {
        self.filters.push(Box::new(filter));
        self.level_mask = filter_chain_mask(&self.filters).intersection(self.append.level_mask());
        self
    }
}

impl Append for Filtered {
    fn level_mask(&self) -> LevelMask {
        self.level_mask
    }

    fn append(&self, record: &Record, ctx: &dyn Context) -> Result<(), Error> {
        if !self.level_mask.contains(record.level()) {
            return Ok(());
        }
        if !eval_filter_chain(&self.filters, record, ctx) {
            return Ok(());
        }
        self.append.append(record, ctx)
    }
}
