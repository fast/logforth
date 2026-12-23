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

//! Appender integration with [`fastrace`].
//!
//! [`FastraceEvent`] records log events onto the active thread-local [`fastrace`] span via
//! [`LocalSpan::add_event`]:
//! - Event name: [`Record::event_name`], falling back to the formatted [`Record::message`] or an
//!   empty string when both are unset;
//! - Event timestamp: recorded natively by `fastrace` in
//!   [`EventRecord::timestamp_unix_ns`](fastrace::collector::EventRecord::timestamp_unix_ns);
//! - Event properties: `("level", record.level().name())` comes first, followed by a `message`
//!   property when a named event has a message, then active [`Context`] entries and
//!   [`Record::attributes`] in order, formatted as strings. Entries named exactly `level` are
//!   skipped. Other repeated keys are preserved.
//!
//! [`FastraceEvent::append`] only records events when the current thread has a sampled local parent
//! span (`sampled == true`) and the `fastrace/enable` Cargo feature is active in the final binary.
//! Otherwise, the record is skipped.
//!
//! # Pipeline composition
//!
//! - Register [`FastraceEvent`] directly with
//!   [`LoggerBuilder::append`](logforth_core::LoggerBuilder::append). [`LocalSpan::add_event`]
//!   reads the calling thread's local span stack, so sending the event through a background worker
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

use std::borrow::Cow;

use fastrace::Event;
use fastrace::collector::SpanContext;
use fastrace::local::LocalSpan;
use logforth_core::append::Append;
use logforth_core::context::Context;
use logforth_core::error::Error;
use logforth_core::kv::Key;
use logforth_core::kv::Value;
use logforth_core::kv::ValueView;
use logforth_core::record::Message;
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
    fn append(&self, record: &Record, ctx: &dyn Context) -> Result<(), Error> {
        if !SpanContext::current_local_parent().is_some_and(|ctx| ctx.sampled) {
            return Ok(());
        }

        let message = record.message().map(Message::to_cow);
        let mut properties = Vec::with_capacity(
            1 + record.attributes().len()
                + usize::from(record.event_name().is_some() && message.is_some()),
        );
        properties.push((Cow::Borrowed("level"), Cow::Borrowed(record.level().name())));
        let name = if let Some(name) = record.event_name() {
            if let Some(message) = message {
                properties.push((Cow::Borrowed("message"), message));
            }
            match record.event_name_static() {
                Some(name) => Cow::Borrowed(name),
                None => Cow::Owned(name.to_owned()),
            }
        } else {
            message.unwrap_or(Cow::Borrowed(""))
        };

        let mut collect = |key: Key, value: Value| {
            if key.as_str() != "level" {
                properties.push((key.to_cow(), format_value(value.view())));
            }
            Ok(())
        };
        ctx.visit(&mut collect)?;
        record.attributes().visit(&mut collect)?;

        LocalSpan::add_event(Event::new(name).with_properties(|| properties));
        Ok(())
    }
}

fn format_value(value: ValueView<'_>) -> Cow<'static, str> {
    match value {
        ValueView::Str(s) => s.to_cow(),
        ValueView::Bool(true) => Cow::Borrowed("true"),
        ValueView::Bool(false) => Cow::Borrowed("false"),
        ValueView::None => Cow::Borrowed("<none>"),
        other => Cow::Owned(other.to_string()),
    }
}
