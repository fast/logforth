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

//! Appender integration with [`fastrace`].
//!
//! [`FastraceEvent`] records log events onto the active thread-local [`fastrace`] span via
//! [`LocalSpan::add_event`]:
//! - Event name: formatted [`Record::payload`];
//! - Event timestamp: recorded natively by `fastrace` in
//!   [`EventRecord::timestamp_unix_ns`](fastrace::collector::EventRecord::timestamp_unix_ns);
//! - Event properties: `("level", record.level().name())`, followed by [`Record::key_values`] and
//!   active [`Diagnostic`] entries formatted as strings.
//!
//! When no local parent span is active on the current thread (including parentless
//! [`LocalCollector`](fastrace::local::LocalCollector) scopes), when the active span context has
//! `sampled == false`, or when the `fastrace/enable` Cargo feature is not enabled in the final
//! application binary, [`FastraceEvent::append`] returns immediately without formatting the payload
//! or visiting key-values and diagnostics.
//!
//! # Pipeline composition
//!
//! - Register [`FastraceEvent`] directly on a synchronous
//!   [`Dispatch`](logforth_core::LoggerBuilder::dispatch) rather than inside
//!   `logforth-append-async`: [`LocalSpan::add_event`] reads the calling thread's local span stack,
//!   which is not present on a background worker thread.
//! - Call [`Logger::flush`](logforth_core::Logger::flush) (or [`fastrace::flush`]) before process
//!   exit so buffered span records reach the configured [`fastrace::collector::Reporter`].
//!
//! # Examples
//!
//! ```
//! use fastrace::Span;
//! use fastrace::collector::Config;
//! use fastrace::collector::ConsoleReporter;
//! use fastrace::collector::SpanContext;
//! use logforth_append_fastrace::FastraceEvent;
//! use logforth_core::LoggerBuilder;
//!
//! fastrace::set_reporter(ConsoleReporter, Config::default());
//!
//! let logger = LoggerBuilder::new()
//!     .dispatch(|d| d.append(FastraceEvent::new()))
//!     .build();
//!
//! {
//!     let root = Span::root("handle_request", SpanContext::random());
//!     let _guard = root.set_local_parent();
//!     logforth_core::info!(logger, ["user_id" = 42u64], "authenticated request");
//! }
//!
//! logger.flush();
//! ```

#![cfg_attr(docsrs, feature(doc_cfg))]
#![deny(missing_docs)]

use std::borrow::Cow;

use fastrace::Event;
use fastrace::collector::SpanContext;
use fastrace::local::LocalSpan;
use logforth_core::Diagnostic;
use logforth_core::Error;
use logforth_core::append::Append;
use logforth_core::kv::KeyView;
use logforth_core::kv::ValueView;
use logforth_core::record::Record;

/// An appender that records log events on the active local [`fastrace`] span.
///
/// # Examples
///
/// ```
/// use logforth_append_fastrace::FastraceEvent;
///
/// const FASTRACE_EVENT: FastraceEvent = FastraceEvent::new();
/// # let _ = FASTRACE_EVENT;
/// ```
#[derive(Default, Debug, Clone)]
#[non_exhaustive]
pub struct FastraceEvent {}

impl FastraceEvent {
    /// Creates a new [`FastraceEvent`] appender.
    pub const fn new() -> Self {
        Self {}
    }
}

impl Append for FastraceEvent {
    fn append(&self, record: &Record, diags: &dyn Diagnostic) -> Result<(), Error> {
        if !SpanContext::current_local_parent().is_some_and(|ctx| ctx.sampled) {
            return Ok(());
        }

        let message = match record.payload_static() {
            Some(msg) => Cow::Borrowed(msg),
            None => Cow::Owned(record.payload().to_string()),
        };

        let mut properties = Vec::with_capacity(1 + record.key_values().len());
        properties.push((Cow::Borrowed("level"), Cow::Borrowed(record.level().name())));

        let mut collect = |key: KeyView, value: ValueView| {
            let k = key.to_cow();
            let v = match value.to_static_str() {
                Some(s) => Cow::Borrowed(s),
                None => Cow::Owned(value.to_string()),
            };
            properties.push((k, v));
            Ok(())
        };
        record.key_values().visit(&mut collect)?;
        diags.visit(&mut collect)?;

        LocalSpan::add_event(Event::new(message).with_properties(|| properties));
        Ok(())
    }

    fn flush(&self) -> Result<(), Error> {
        fastrace::flush();
        Ok(())
    }
}
