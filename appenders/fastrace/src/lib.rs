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
//! - Event name: the non-empty string value of `"event_name"` in [`Record::key_values`], or the
//!   formatted [`Record::payload`] otherwise;
//! - Event timestamp: recorded natively by `fastrace` in
//!   [`EventRecord::timestamp_unix_ns`](fastrace::collector::EventRecord::timestamp_unix_ns);
//! - Event properties: `("level", record.level().name())` comes first. When `"event_name"` supplies
//!   the name, a non-empty formatted payload follows as `"message"` and record entries named
//!   `"event_name"` are consumed. Remaining record entries and all active [`Diagnostic`] entries
//!   follow in order, formatted as strings.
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

const KEY_EVENT_NAME: &str = "event_name";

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

        let event_name =
            record
                .key_values()
                .get(KEY_EVENT_NAME)
                .and_then(|value| match value.to_static_str() {
                    Some(s) => Some(Cow::Borrowed(s)),
                    None => value.to_str().map(|s| Cow::Owned(s.to_owned())),
                });
        let (name, message_prop, consumed_event_name) = match event_name {
            Some(name) if !name.is_empty() => {
                (name, (!message.is_empty()).then_some(message), true)
            }
            _ => (message, None, false),
        };

        let mut properties = Vec::with_capacity(
            1 + usize::from(message_prop.is_some())
                + record
                    .key_values()
                    .len()
                    .saturating_sub(usize::from(consumed_event_name)),
        );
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
        for (key, value) in record.key_values().iter() {
            if consumed_event_name && key.as_str() == KEY_EVENT_NAME {
                continue;
            }
            collect(key, value)?;
        }
        diags.visit(&mut collect)?;

        LocalSpan::add_event(Event::new(name).with_properties(|| properties));
        Ok(())
    }
}
