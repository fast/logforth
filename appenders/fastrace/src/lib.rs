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
//! - [`Event::new`] uses [`Record::event_name`] when set and falls back to the formatted
//!   [`Record::payload`] otherwise.
//! - Event timestamp: recorded natively by `fastrace` in
//!   [`EventRecord::timestamp_unix_ns`](fastrace::collector::EventRecord::timestamp_unix_ns);
//! - Event properties start with `("level", record.level().name())`. Named events include the
//!   non-empty payload as a `"message"` property. [`Record::key_values`] and active [`Diagnostic`]
//!   entries follow as strings.
//!
//! [`FastraceEvent::append`] only records events when the current thread has a sampled local parent
//! span (`sampled == true`) and the `fastrace/enable` Cargo feature is active in the final binary.
//! Otherwise, the record is skipped.
//!
//! # Pipeline composition
//!
//! - Register [`FastraceEvent`] directly with
//!   [`LoggerBuilder::append`](logforth_core::LoggerBuilder::append). [`LocalSpan::add_event`]
//!   reads the calling thread’s local span stack, so sending the event through a background worker
//!   loses that context.
//! - Call [`fastrace::flush`] before process exit so buffered span records reach the configured
//!   [`fastrace::collector::Reporter`].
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
//! let logger = LoggerBuilder::new().append(FastraceEvent::new()).build();
//!
//! {
//!     let root = Span::root("handle_request", SpanContext::random());
//!     let _guard = root.set_local_parent();
//!     logforth_core::info!(logger, ["user_id" = 42u64], "authenticated request");
//! }
//!
//! fastrace::flush();
//! ```

#![cfg_attr(docsrs, feature(doc_cfg))]
#![deny(missing_docs)]

use std::borrow::Cow;

use fastrace::Event;
use fastrace::collector::SpanContext;
use fastrace::local::LocalSpan;
use logforth_core::append::Append;
use logforth_core::diagnostic::Diagnostic;
use logforth_core::error::Error;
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

        let (event_name, message_prop) = match record.event_name() {
            Some(name) => (
                Cow::Borrowed(name),
                (!message.is_empty()).then_some(message),
            ),
            None => (message, None),
        };
        let mut properties =
            Vec::with_capacity(1 + usize::from(message_prop.is_some()) + record.key_values().len());
        properties.push((Cow::Borrowed("level"), Cow::Borrowed(record.level().name())));
        if let Some(message) = message_prop {
            properties.push((Cow::Borrowed("message"), message));
        }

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

        LocalSpan::add_event(Event::new(event_name).with_properties(|| properties));
        Ok(())
    }
}
