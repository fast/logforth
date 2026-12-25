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

//! Context integration with [`fastrace`].
//!
//! [`FastraceContext`] checks for an active local [`fastrace`] span on the current thread.
//! When a span is present, it visits three well-known structured fields:
//! - `"trace_id"`: 32-character lowercase hexadecimal `TraceId`;
//! - `"span_id"`: 16-character lowercase hexadecimal `SpanId`;
//! - `"trace_flags"`: two lowercase hexadecimal digits encoding W3C trace flags (`"01"` when
//!   sampled, `"00"` otherwise).
//!
//! Following [`fastrace`]'s library convention, this crate does not enable the `fastrace/enable`
//! Cargo feature on its own; enable `fastrace/enable` in the final application binary for span
//! contexts to be active at runtime.
//!
//! # Examples
//!
//! ```
//! use fastrace::Span;
//! use fastrace::collector::SpanContext;
//! use logforth_context_fastrace::FastraceContext;
//! use logforth_core::LoggerBuilder;
//! use logforth_core::append::Testing;
//! use logforth_core::record::Level;
//! use logforth_core::record::Message;
//! use logforth_core::record::RecordBuilder;
//!
//! let logger = LoggerBuilder::new()
//!     .context(FastraceContext::new())
//!     .append(Testing::new())
//!     .build();
//!
//! let root = Span::root("root", SpanContext::random());
//! let _guard = root.set_local_parent();
//! let record = RecordBuilder::now()
//!     .level(Level::Info)
//!     .message(Message::new("inside span"))
//!     .build();
//! logger.log(&record);
//! ```

use fastrace::collector::SpanContext;
use logforth_core::context::Context;
use logforth_core::error::Error;
use logforth_core::kv::Key;
use logforth_core::kv::Value;
use logforth_core::kv::Visitor;

// Keep synchronized with "Appendix: Key-Value Naming Conventions" in DESIGN.md.
const KEY_TRACE_ID: &str = "trace_id";
const KEY_SPAN_ID: &str = "span_id";
const KEY_TRACE_FLAGS: &str = "trace_flags";
const HEX_LOWER: &[u8; 16] = b"0123456789abcdef";

fn encode_hex<const BYTES: usize, const HEX_LEN: usize>(bytes: [u8; BYTES]) -> [u8; HEX_LEN] {
    let mut out = [0u8; HEX_LEN];
    for (i, byte) in bytes.into_iter().enumerate() {
        out[i * 2] = HEX_LOWER[usize::from(byte >> 4)];
        out[i * 2 + 1] = HEX_LOWER[usize::from(byte & 0x0f)];
    }
    out
}

/// A [`Context`] that enriches log records with `"trace_id"`, `"span_id"`, and `"trace_flags"`
/// from the active local [`fastrace`] span. `"trace_flags"` encodes W3C trace flags as two
/// lowercase hexadecimal digits (`"01"` when sampled, `"00"` otherwise).
///
/// When no local parent span is active on the current thread, [`Context::visit`] is a no-op.
///
/// # Examples
///
/// ```
/// use logforth_context_fastrace::FastraceContext;
///
/// const CTX: FastraceContext = FastraceContext::new();
/// # let _ = CTX;
/// ```
#[derive(Default, Debug, Clone)]
#[non_exhaustive]
pub struct FastraceContext {}

impl FastraceContext {
    /// Creates a new [`FastraceContext`].
    pub const fn new() -> Self {
        Self {}
    }
}

impl Context for FastraceContext {
    fn visit(&self, visitor: &mut dyn Visitor) -> Result<(), Error> {
        if let Some(span) = SpanContext::current_local_parent() {
            let SpanContext {
                trace_id,
                span_id,
                sampled,
            } = span;

            let (trace_id, span_id) = (
                encode_hex::<16, 32>(trace_id.0.to_be_bytes()),
                encode_hex::<8, 16>(span_id.0.to_be_bytes()),
            );

            let (trace_id, span_id) = (
                str::from_utf8(&trace_id).expect("hexadecimal encoding is valid UTF-8"),
                str::from_utf8(&span_id).expect("hexadecimal encoding is valid UTF-8"),
            );

            visitor.visit(Key::new(KEY_TRACE_ID), Value::str(trace_id))?;
            visitor.visit(Key::new(KEY_SPAN_ID), Value::str(span_id))?;
            visitor.visit(
                Key::new(KEY_TRACE_FLAGS),
                Value::static_str(if sampled { "01" } else { "00" }),
            )?;
        }

        Ok(())
    }
}
