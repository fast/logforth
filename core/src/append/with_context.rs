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

use crate::append::Append;
use crate::context::Context;
use crate::context::ContextFields;
use crate::error::Error;
use crate::kv::KeyOwned;
use crate::kv::ValueOwned;
use crate::record::LevelMask;
use crate::record::Record;

/// A combinator that adds context sources after the incoming context.
///
/// Sources are visited in registration order. Wrapping a [`Filtered`](crate::append::Filtered)
/// combinator makes the added context visible to both its filters and its inner appender.
///
/// # Examples
///
/// ```
/// use logforth_core::LoggerBuilder;
/// use logforth_core::append::Filtered;
/// use logforth_core::append::Stderr;
/// use logforth_core::append::WithContext;
/// use logforth_core::filter::LevelFilter;
/// use logforth_core::record::Level;
/// use logforth_core::record::Message;
/// use logforth_core::record::RecordBuilder;
///
/// let warnings = Filtered::new(Stderr::new()).filter(LevelFilter::MoreSevereEqual(Level::Warn));
/// let appender = WithContext::new(warnings).fields([("destination", "alerts")]);
/// let logger = LoggerBuilder::new().append(appender).build();
/// let record = RecordBuilder::now()
///     .level(Level::Warn)
///     .message(Message::new("disk space low"))
///     .build();
/// logger.log(&record);
/// ```
#[derive(Debug)]
pub struct WithContext {
    contexts: Vec<Box<dyn Context>>,
    append: Box<dyn Append>,
}

impl WithContext {
    /// Wraps an appender with no additional context sources.
    pub fn new(append: impl Append) -> Self {
        Self {
            contexts: vec![],
            append: Box::new(append),
        }
    }

    /// Adds a context source for records delivered to the wrapped appender.
    pub fn context(mut self, context: impl Context + 'static) -> Self {
        self.contexts.push(Box::new(context));
        self
    }

    /// Adds owned context fields for records delivered to the wrapped appender.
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
}

impl Append for WithContext {
    fn level_mask(&self) -> LevelMask {
        self.append.level_mask()
    }

    fn append(&self, record: &Record, ctx: &dyn Context) -> Result<(), Error> {
        if self.contexts.is_empty() {
            return self.append.append(record, ctx);
        }
        let combined: [&dyn Context; 2] = [ctx, &self.contexts];
        self.append.append(record, &combined)
    }
}
