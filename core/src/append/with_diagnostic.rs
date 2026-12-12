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
use crate::diagnostic::Diagnostic;
use crate::diagnostic::OwnedDiagnostic;
use crate::error::Error;
use crate::kv::KeyOwned;
use crate::kv::ValueOwned;
use crate::record::LevelMask;
use crate::record::Record;

/// An appender that adds diagnostic sources after the incoming context.
///
/// Sources are visited in registration order. Wrapping a [`Filtered`](crate::append::Filtered)
/// appender makes the added context visible to both its filters and its sink.
///
/// # Examples
///
/// ```
/// use logforth_core::LoggerBuilder;
/// use logforth_core::append::Filtered;
/// use logforth_core::append::Stderr;
/// use logforth_core::append::WithDiagnostic;
/// use logforth_core::filter::LevelFilter;
/// use logforth_core::record::Level;
///
/// let warnings = Filtered::new(Stderr::new()).filter(LevelFilter::MoreSevereEqual(Level::Warn));
/// let sink = WithDiagnostic::new(warnings).with_fields([("destination", "alerts")]);
/// let logger = LoggerBuilder::new().append(sink).build();
/// logforth_core::warn!(logger, "disk space low");
/// ```
#[derive(Debug)]
pub struct WithDiagnostic {
    diagnostics: Vec<Box<dyn Diagnostic>>,
    append: Box<dyn Append>,
}

impl WithDiagnostic {
    /// Wraps an appender with no additional diagnostic sources.
    pub fn new(append: impl Append) -> Self {
        Self {
            diagnostics: vec![],
            append: Box::new(append),
        }
    }

    /// Adds a diagnostic source for records delivered to the wrapped appender.
    pub fn diagnostic(mut self, diagnostic: impl Diagnostic + 'static) -> Self {
        self.diagnostics.push(Box::new(diagnostic));
        self
    }

    /// Adds owned diagnostic fields for records delivered to the wrapped appender.
    ///
    /// Empty input is a no-op and does not allocate a diagnostic source.
    pub fn with_fields<K, V, I>(self, kvs: I) -> Self
    where
        K: Into<KeyOwned>,
        V: Into<ValueOwned>,
        I: IntoIterator<Item = (K, V)>,
    {
        let diagnostic = OwnedDiagnostic::new(kvs);
        if diagnostic.is_empty() {
            return self;
        }
        self.diagnostic(diagnostic)
    }
}

impl Append for WithDiagnostic {
    fn level_mask(&self) -> LevelMask {
        self.append.level_mask()
    }

    fn append(&self, record: &Record, diags: &dyn Diagnostic) -> Result<(), Error> {
        if self.diagnostics.is_empty() {
            return self.append.append(record, diags);
        }
        let combined: [&dyn Diagnostic; 2] = [diags, &self.diagnostics];
        self.append.append(record, &combined)
    }
}
