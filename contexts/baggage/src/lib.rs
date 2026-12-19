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

#![cfg_attr(docsrs, feature(doc_cfg))]
#![deny(missing_docs)]

//! Selected [`Baggage`] fields as Logforth [`Context`].
//!
//! Register [`BaggageContext`] once. It reads the active snapshot when the logger visits its
//! context, including inside [`Baggage::scope`] and [`Baggage::scope_async`]. An async appender
//! captures those fields on the emitting thread.
//!
//! # Examples
//!
//! ```
//! use logforth_context_baggage::Baggage;
//! use logforth_context_baggage::BaggageContext;
//! use logforth_core::LoggerBuilder;
//! use logforth_core::append::Testing;
//!
//! let logger = LoggerBuilder::new()
//!     .context(BaggageContext::new(&["request_id"]))
//!     .append(Testing::new())
//!     .build();
//!
//! let request = Baggage::from([("request_id", "007")]);
//! request.scope(|| logforth_core::info!(logger, ["attempt" = 2_u64], "retry"));
//! ```

pub use baggage::Baggage;
use logforth_core::context::Context;
use logforth_core::error::Error;
use logforth_core::kv::Key;
use logforth_core::kv::Value;
use logforth_core::kv::Visitor;

/// A [`Context`] that reads selected string fields from [`Baggage::current`].
///
/// Visits present keys in the configured order, skipping missing keys and per-member properties.
/// Values keep their original text, including leading zeros. Supply typed local fields separately
/// through [`Logger::with_fields`][logforth_core::Logger::with_fields] or event attributes.
///
/// Incoming baggage can contain untrusted data. Select only keys suitable for the destination
/// and validate their values before entering the scope.
#[derive(Debug, Clone)]
pub struct BaggageContext {
    keys: &'static [&'static str],
}

impl BaggageContext {
    /// Selects the case-sensitive keys to visit. An empty list selects no fields.
    pub const fn new(keys: &'static [&'static str]) -> Self {
        Self { keys }
    }
}

impl Context for BaggageContext {
    fn visit(&self, visitor: &mut dyn Visitor) -> Result<(), Error> {
        let baggage = Baggage::current();
        for &key in self.keys {
            if let Some(value) = baggage.get(key) {
                visitor.visit(Key::new(key), Value::str(value))?;
            }
        }
        Ok(())
    }
}
