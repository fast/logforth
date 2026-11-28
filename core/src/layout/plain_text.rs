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

use std::io::Write;
use std::time::SystemTime;

use crate::Diagnostic;
use crate::Error;
use crate::Layout;
use crate::kv::KeyView;
use crate::kv::ValueView;
use crate::record::Record;

/// A zero-dependency layout that formats log records as single-line plain text.
///
/// Timestamps are rendered as signed nanoseconds relative to [`SystemTime::UNIX_EPOCH`], followed
/// by the right-aligned 6-character severity name, module path, source filename and line number,
/// message payload, [`Record::key_values`], and [`Diagnostic`] entries:
///
/// ```text
/// 1760092868730397000  ERROR simple: simple.rs:24 Hello error!
/// 1760092868730572000   WARN simple: simple.rs:25 Hello warn!
/// 1760092868730576000   INFO simple: simple.rs:26 Hello info!
/// 1760092868730579000  DEBUG simple: simple.rs:27 Hello debug!
/// 1760092868730581000  TRACE simple: simple.rs:28 Hello trace!
/// ```
///
/// # Examples
///
/// ```
/// use logforth_core::layout::PlainTextLayout;
///
/// let text_layout = PlainTextLayout::default();
/// ```
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct PlainTextLayout {}

impl PlainTextLayout {
    /// Creates a new [`PlainTextLayout`].
    pub const fn new() -> Self {
        Self {}
    }
}

impl Layout for PlainTextLayout {
    fn format(
        &self,
        record: &Record,
        diags: &dyn Diagnostic,
        buf: &mut Vec<u8>,
    ) -> Result<(), Error> {
        match record.time().duration_since(SystemTime::UNIX_EPOCH) {
            Ok(dur) => write!(buf, "{}", dur.as_nanos()).unwrap(),
            Err(err) => write!(buf, "-{}", err.duration().as_nanos()).unwrap(),
        }

        let level = record.level().name();
        write!(buf, " {level:>6}").unwrap();

        if let Some(module_path) = record.module_path().filter(|s| !s.is_empty()) {
            write!(buf, " {module_path}:").unwrap();
        }

        if let Some(file) = record.filename() {
            match record.line() {
                Some(line) => write!(buf, " {file}:{line}").unwrap(),
                None => write!(buf, " {file}").unwrap(),
            }
        }

        // Drop the separator space if the formatted payload was empty.
        let msg_start = buf.len();
        write!(buf, " {}", record.payload()).unwrap();
        if buf.len() == msg_start + 1 {
            buf.truncate(msg_start);
        }

        let mut visit = |key: KeyView, value: ValueView| {
            write!(buf, " {key}={value}").unwrap();
            Ok(())
        };
        record.key_values().visit(&mut visit)?;
        diags.visit(&mut visit)
    }
}
