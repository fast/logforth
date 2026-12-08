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

use std::fmt;
use std::fmt::Write;
use std::time::SystemTime;

use crate::diagnostic::Diagnostic;
use crate::error::Error;
use crate::kv::KeyView;
use crate::kv::ValueView;
use crate::kv::Visitor;
use crate::layout::Layout;
use crate::record::Record;

/// A zero-dependency layout that formats log records as plain text.
///
/// The output format is intended for human inspection and carries no SemVer stability guarantee.
/// Use a structured layout such as JSON or logfmt for machine parsing.
///
/// Timestamps are rendered as signed nanoseconds relative to [`SystemTime::UNIX_EPOCH`], followed
/// by the right-aligned 6-character severity name, module path, source location, message payload,
/// [`Record::key_values`], and [`Diagnostic`] entries. The source location is
/// `filename:line:column` when [`Record::filename`] is set, defaulting an unset line or column to
/// `0`. The location is omitted when the filename is unset.
///
/// ```text
/// 1760092868730397000  ERROR simple: simple.rs:24:5 Hello error!
/// 1760092868730572000   WARN simple: simple.rs:25:5 Hello warn!
/// 1760092868730576000   INFO simple: simple.rs:26:5 Hello info!
/// 1760092868730579000  DEBUG simple: simple.rs:27:5 Hello debug!
/// 1760092868730581000  TRACE simple: simple.rs:28:5 Hello trace!
/// ```
///
/// # Errors
///
/// [`Layout::format`] returns an [`Error`] without modifying `buf` if formatting the record or
/// visiting key-values or diagnostics fails.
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

    fn do_format(
        &self,
        record: &Record,
        diags: &dyn Diagnostic,
        buf: &mut Vec<u8>,
    ) -> Result<(), Error> {
        fn make_error(err: fmt::Error) -> Error {
            Error::new("failed to format log record").with_source(err)
        }

        struct FmtBuf<'a>(&'a mut Vec<u8>);

        impl Write for FmtBuf<'_> {
            fn write_str(&mut self, s: &str) -> fmt::Result {
                self.0.extend_from_slice(s.as_bytes());
                Ok(())
            }
        }

        impl Visitor for FmtBuf<'_> {
            fn visit(&mut self, key: KeyView, value: ValueView) -> Result<(), Error> {
                write!(self, " {key}={value}").map_err(make_error)
            }
        }

        let mut writer = FmtBuf(buf);
        match record.time().duration_since(SystemTime::UNIX_EPOCH) {
            Ok(dur) => write!(writer, "{}", dur.as_nanos()).map_err(make_error)?,
            Err(err) => write!(writer, "-{}", err.duration().as_nanos()).map_err(make_error)?,
        }

        let level = record.level().name();
        write!(writer, " {level:>6}").map_err(make_error)?;

        if let Some(module_path) = record.module_path() {
            write!(writer, " {module_path}:").map_err(make_error)?;
        }

        if let Some(file) = record.filename() {
            let line = record.line().unwrap_or_default();
            let column = record.column().unwrap_or_default();
            write!(writer, " {file}:{line}:{column}").map_err(make_error)?;
        }

        let msg_start = writer.0.len();
        writer.0.push(b' ');
        write!(writer, "{}", record.payload()).map_err(make_error)?;
        if writer.0.len() == msg_start + 1 {
            writer.0.pop();
        }

        record.key_values().visit(&mut writer)?;
        diags.visit(&mut writer)
    }
}

impl Layout for PlainTextLayout {
    fn format(
        &self,
        record: &Record,
        diags: &dyn Diagnostic,
        buf: &mut Vec<u8>,
    ) -> Result<(), Error> {
        let start_len = buf.len();
        if let Err(err) = self.do_format(record, diags, buf) {
            buf.truncate(start_len);
            return Err(err);
        }
        Ok(())
    }
}
