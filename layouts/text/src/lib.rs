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

//! Single-line human-readable text layout with timezone-aware timestamps and optional ANSI colors.
//!
//! [`TextLayout`] implements [`Layout`] by rendering:
//! - an RFC 3339 timestamp with configurable fractional-second [`TextLayout::precision`] and
//!   timezone offset or UTC `Z` suffix (unless hidden with [`TextLayout::no_timestamp`]);
//! - the right-aligned 6-character severity name, uncolored by default, with optional per-band ANSI
//!   colors enabled by [`TextLayout::color`] or resolved by [`TextLayout::color_for`];
//! - the module path (unless unset or hidden with [`TextLayout::no_module_path`]);
//! - the source location as `filename:line:column`, defaulting an unset line or column to `0`
//!   (omitted when the filename is unset or [`TextLayout::no_file`] is set);
//! - the message payload, followed by [`Record::key_values`] and [`Diagnostic`] entries as
//!   `key=value` pairs.
//!
//! Both [`anstyle`] and [`jiff`] are re-exported at the crate root so callers can configure
//! [`Color`] and [`TimeZone`] without adding separate dependencies.
//!
//! # Examples
//!
//! ```
//! use logforth_core::LoggerBuilder;
//! use logforth_core::append::Testing;
//! use logforth_layout_text::TextLayout;
//!
//! let layout = TextLayout::new().utc().color_for(&std::io::stderr());
//! let logger = LoggerBuilder::new()
//!     .dispatch(|d| d.append(Testing::new().with_layout(layout)))
//!     .build();
//!
//! logforth_core::info!(logger, ["port" = 8080], "server started");
//! ```

#![cfg_attr(docsrs, feature(doc_cfg))]
#![deny(missing_docs)]

pub extern crate anstyle;
pub extern crate jiff;

use std::ffi::OsStr;
use std::fmt;
use std::fmt::Write;
use std::io;

use anstyle::AnsiColor;
use anstyle::Color;
use anstyle::Style;
use jiff::Timestamp;
use jiff::fmt::temporal::DateTimePrinter;
use jiff::tz::TimeZone;
use logforth_core::Diagnostic;
use logforth_core::Error;
use logforth_core::kv::KeyView;
use logforth_core::kv::ValueView;
use logforth_core::kv::Visitor;
use logforth_core::layout::Layout;
use logforth_core::record::Level;
use logforth_core::record::Record;

/// A [`Layout`] that formats log records as single-line, optionally colored text.
///
/// Output format:
///
/// ```text
/// 2024-08-11T22:44:57.172105+08:00  ERROR file: file.rs:51:5 Hello error!
/// 2024-08-11T22:44:57.172219+08:00   WARN file: file.rs:52:5 Hello warn!
/// 2024-08-11T22:44:57.172276+08:00   INFO file: file.rs:53:5 Hello info!
/// 2024-08-11T22:44:57.172329+08:00  DEBUG file: file.rs:54:5 Hello debug!
/// 2024-08-11T22:44:57.172382+08:00  TRACE file: file.rs:55:5 Hello trace!
/// ```
///
/// # Coloring
///
/// Severity labels are uncolored by default. Use [`TextLayout::color`] to set coloring explicitly
/// or [`TextLayout::color_for`] to resolve it for an output stream. The last call wins.
///
/// Customize the palette independently of whether coloring is enabled with
/// [`TextLayout::fatal_color`], [`TextLayout::error_color`], [`TextLayout::warn_color`],
/// [`TextLayout::info_color`], [`TextLayout::debug_color`], and [`TextLayout::trace_color`].
///
/// # Source Location and Timestamps
///
/// The module path is shown when set unless hidden with [`TextLayout::no_module_path`]. The
/// source location is `filename:line:column`, defaulting an unset line or column to `0`. It is
/// omitted when the filename is unset or [`TextLayout::no_file`] is set.
///
/// Timestamps can be hidden with [`TextLayout::no_timestamp`], or configured with
/// [`TextLayout::precision`] (default: `6` for microseconds), [`TextLayout::timezone`] (default:
/// [`TimeZone::system`]), and [`TextLayout::utc`].
///
/// # Errors
///
/// [`Layout::format`] returns an [`Error`] without modifying `buf` if timestamps are enabled and
/// [`Record::time`] is outside the range of [`Timestamp`], if formatting fails, or if visiting
/// key-values or diagnostics fails.
///
/// # Examples
///
/// ```
/// use logforth_layout_text::TextLayout;
/// use logforth_layout_text::anstyle::AnsiColor;
///
/// let layout = TextLayout::new()
///     .utc()
///     .color(true)
///     .info_color(AnsiColor::Cyan);
/// ```
#[derive(Debug, Clone)]
pub struct TextLayout {
    colors: LevelColor,
    color: bool,
    no_module_path: bool,
    no_file: bool,
    no_timestamp: bool,
    precision: u8,
    timezone: Option<TimeZone>,
}

impl Default for TextLayout {
    fn default() -> Self {
        Self::new()
    }
}

impl TextLayout {
    /// Creates a new [`TextLayout`] with uncolored severity labels, microsecond timestamp
    /// precision, and the system timezone.
    pub fn new() -> Self {
        Self {
            colors: LevelColor::default(),
            color: false,
            no_module_path: false,
            no_file: false,
            no_timestamp: false,
            precision: 6,
            timezone: Some(TimeZone::system()),
        }
    }

    /// Sets the foreground color for fatal levels (`Fatal`..=`Fatal4`). Defaults to
    /// [`AnsiColor::BrightRed`].
    pub fn fatal_color(mut self, color: impl Into<Color>) -> Self {
        self.colors.fatal = color.into();
        self
    }

    /// Sets the foreground color for error levels (`Error`..=`Error4`). Defaults to
    /// [`AnsiColor::Red`].
    pub fn error_color(mut self, color: impl Into<Color>) -> Self {
        self.colors.error = color.into();
        self
    }

    /// Sets the foreground color for warn levels (`Warn`..=`Warn4`). Defaults to
    /// [`AnsiColor::Yellow`].
    pub fn warn_color(mut self, color: impl Into<Color>) -> Self {
        self.colors.warn = color.into();
        self
    }

    /// Sets the foreground color for info levels (`Info`..=`Info4`). Defaults to
    /// [`AnsiColor::Green`].
    pub fn info_color(mut self, color: impl Into<Color>) -> Self {
        self.colors.info = color.into();
        self
    }

    /// Sets the foreground color for debug levels (`Debug`..=`Debug4`). Defaults to
    /// [`AnsiColor::Blue`].
    pub fn debug_color(mut self, color: impl Into<Color>) -> Self {
        self.colors.debug = color.into();
        self
    }

    /// Sets the foreground color for trace levels (`Trace`..=`Trace4`). Defaults to
    /// [`AnsiColor::Magenta`].
    pub fn trace_color(mut self, color: impl Into<Color>) -> Self {
        self.colors.trace = color.into();
        self
    }

    /// Enables or disables ANSI coloring of severity labels regardless of stream or environment.
    pub fn color(mut self, enabled: bool) -> Self {
        self.color = enabled;
        self
    }

    /// Resolves ANSI coloring of severity labels for `stream` at the time of this call.
    ///
    /// A non-empty `NO_COLOR` disables color. Otherwise, a non-empty `CLICOLOR_FORCE` other than
    /// `0` enables color. In all other cases, coloring follows [`io::IsTerminal::is_terminal`].
    pub fn color_for(mut self, stream: &impl io::IsTerminal) -> Self {
        self.color = resolve_color(
            stream.is_terminal(),
            std::env::var_os("NO_COLOR").as_deref(),
            std::env::var_os("CLICOLOR_FORCE").as_deref(),
        );
        self
    }

    /// Omits the module path from formatted records.
    pub fn no_module_path(mut self) -> Self {
        self.no_module_path = true;
        self
    }

    /// Omits the source filename, line number, and column number from formatted records.
    pub fn no_file(mut self) -> Self {
        self.no_file = true;
        self
    }

    /// Omits the timestamp from formatted records.
    pub fn no_timestamp(mut self) -> Self {
        self.no_timestamp = true;
        self
    }

    /// Sets the number of fractional-second digits for formatted timestamps.
    ///
    /// Defaults to `6` (microseconds). `0` omits the fractional component (`3` for milliseconds,
    /// `9` for nanoseconds); values greater than `9` are clamped to `9`.
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_layout_text::TextLayout;
    ///
    /// let layout = TextLayout::new().precision(3);
    /// ```
    pub fn precision(mut self, precision: u8) -> Self {
        self.precision = precision;
        self
    }

    /// Formats record timestamps with the numeric offset of `tz` (`+HH:MM`, or `+00:00` for
    /// [`TimeZone::UTC`]).
    ///
    /// Defaults to [`TimeZone::system`]. Overrides any prior call to [`TextLayout::utc`].
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_layout_text::TextLayout;
    /// use logforth_layout_text::jiff::tz::TimeZone;
    ///
    /// let layout = TextLayout::new().timezone(TimeZone::UTC);
    /// ```
    pub fn timezone(mut self, tz: TimeZone) -> Self {
        self.timezone = Some(tz);
        self
    }

    /// Formats record timestamps in UTC with the `Z` (Zulu) suffix instead of a numeric offset.
    ///
    /// Overrides any prior call to [`TextLayout::timezone`].
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_layout_text::TextLayout;
    ///
    /// let layout = TextLayout::new().utc();
    /// ```
    pub fn utc(mut self) -> Self {
        self.timezone = None;
        self
    }

    fn do_format(
        &self,
        record: &Record,
        diags: &dyn Diagnostic,
        buf: &mut Vec<u8>,
    ) -> Result<(), Error> {
        if !self.no_timestamp {
            let ts = Timestamp::try_from(record.time())
                .map_err(|err| Error::new("invalid record timestamp").with_source(err))?;
            let printer = DateTimePrinter::new().precision(Some(self.precision));
            match &self.timezone {
                Some(tz) => printer.print_timestamp_with_offset(&ts, tz.to_offset(ts), &mut *buf),
                None => printer.print_timestamp(&ts, &mut *buf),
            }
            .map_err(|err| Error::new("failed to format record timestamp").with_source(err))?;
            buf.push(b' ');
        }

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
        let level = record.level().name();
        let style = if self.color {
            self.colors.color_for(record.level()).on_default()
        } else {
            Style::new()
        };
        write!(writer, "{style}{level:>6}{style:#}").map_err(make_error)?;

        if !self.no_module_path
            && let Some(module_path) = record.module_path()
        {
            write!(writer, " {module_path}:").map_err(make_error)?;
        }

        if !self.no_file
            && let Some(file) = record.filename()
        {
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

impl Layout for TextLayout {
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

fn resolve_color(
    is_terminal: bool,
    no_color: Option<&OsStr>,
    clicolor_force: Option<&OsStr>,
) -> bool {
    if no_color.is_some_and(|v| !v.is_empty()) {
        return false;
    }
    if clicolor_force.is_some_and(|v| !v.is_empty() && v != "0") {
        return true;
    }
    is_terminal
}

/// Colors for different log levels.
#[derive(Debug, Clone, Copy)]
struct LevelColor {
    fatal: Color,
    error: Color,
    warn: Color,
    info: Color,
    debug: Color,
    trace: Color,
}

impl Default for LevelColor {
    fn default() -> Self {
        Self {
            fatal: Color::Ansi(AnsiColor::BrightRed),
            error: Color::Ansi(AnsiColor::Red),
            warn: Color::Ansi(AnsiColor::Yellow),
            info: Color::Ansi(AnsiColor::Green),
            debug: Color::Ansi(AnsiColor::Blue),
            trace: Color::Ansi(AnsiColor::Magenta),
        }
    }
}

impl LevelColor {
    const fn color_for(self, level: Level) -> Color {
        match level {
            Level::Fatal | Level::Fatal2 | Level::Fatal3 | Level::Fatal4 => self.fatal,
            Level::Error | Level::Error2 | Level::Error3 | Level::Error4 => self.error,
            Level::Warn | Level::Warn2 | Level::Warn3 | Level::Warn4 => self.warn,
            Level::Info | Level::Info2 | Level::Info3 | Level::Info4 => self.info,
            Level::Debug | Level::Debug2 | Level::Debug3 | Level::Debug4 => self.debug,
            Level::Trace | Level::Trace2 | Level::Trace3 | Level::Trace4 => self.trace,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_color_for_terminal_and_environment() {
        for is_terminal in [false, true] {
            for no_color in [None, Some(""), Some("0"), Some("1")] {
                for clicolor_force in [None, Some(""), Some("0"), Some("1")] {
                    let expected = match (no_color, clicolor_force) {
                        (Some("0" | "1"), _) => false,
                        (_, Some("1")) => true,
                        _ => is_terminal,
                    };
                    assert_eq!(
                        resolve_color(
                            is_terminal,
                            no_color.map(OsStr::new),
                            clicolor_force.map(OsStr::new)
                        ),
                        expected,
                        "terminal={is_terminal}, NO_COLOR={no_color:?}, CLICOLOR_FORCE={clicolor_force:?}"
                    );
                }
            }
        }
    }
}
