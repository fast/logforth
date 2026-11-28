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
//! - an ISO 8601 timestamp with microsecond precision in the configured [`TimeZone`] (or a custom
//!   [`TextLayout::timestamp_format`] callback);
//! - the right-aligned 6-character severity name, optionally colored per severity band via
//!   [`colored`];
//! - the module path (unless unset or hidden with [`TextLayout::no_module_path`]);
//! - the source filename and line number (unless unset or hidden with [`TextLayout::no_file`]);
//! - the message payload, followed by [`Record::key_values`] and [`Diagnostic`] entries as
//!   `key=value` pairs.
//!
//! Both [`colored`] and [`jiff`] are re-exported at the crate root so callers can configure
//! [`Color`] and [`TimeZone`] without adding separate dependencies.
//!
//! # Examples
//!
//! ```
//! use logforth_core::LoggerBuilder;
//! use logforth_core::append::Testing;
//! use logforth_layout_text::TextLayout;
//! use logforth_layout_text::jiff::tz::TimeZone;
//!
//! let layout = TextLayout::new().timezone(TimeZone::UTC).no_color();
//! let logger = LoggerBuilder::new()
//!     .dispatch(|d| d.append(Testing::new().with_layout(layout)))
//!     .build();
//!
//! logforth_core::info!(logger, ["port" = 8080], "server started");
//! ```

#![cfg_attr(docsrs, feature(doc_cfg))]
#![deny(missing_docs)]

pub extern crate colored;
pub extern crate jiff;

use std::io::Write;

use colored::Color;
use colored::ColoredString;
use colored::Colorize;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use logforth_core::Diagnostic;
use logforth_core::Error;
use logforth_core::kv::KeyView;
use logforth_core::kv::ValueView;
use logforth_core::layout::Layout;
use logforth_core::record::Level;
use logforth_core::record::Record;

/// A [`Layout`] that formats log records as single-line, optionally colored text.
///
/// Output format:
///
/// ```text
/// 2024-08-11T22:44:57.172105+08:00  ERROR file: file.rs:51 Hello error!
/// 2024-08-11T22:44:57.172219+08:00   WARN file: file.rs:52 Hello warn!
/// 2024-08-11T22:44:57.172276+08:00   INFO file: file.rs:53 Hello info!
/// 2024-08-11T22:44:57.172329+08:00  DEBUG file: file.rs:54 Hello debug!
/// 2024-08-11T22:44:57.172382+08:00  TRACE file: file.rs:55 Hello trace!
/// ```
///
/// # Coloring
///
/// Unless disabled via [`TextLayout::no_color`], severity labels are colored with [`colored`]
/// (`CLICOLOR_FORCE`, `NO_COLOR`, `CLICOLOR`, `stdout` terminal detection, and
/// [`colored::control::set_override`]). Pass [`TextLayout::no_color`] when attaching `TextLayout`
/// to file or non-terminal sinks so running inside an interactive terminal does not emit ANSI
/// escape sequences into log files.
///
/// Customize per-band foreground colors with [`TextLayout::fatal_color`],
/// [`TextLayout::error_color`], [`TextLayout::warn_color`], [`TextLayout::info_color`],
/// [`TextLayout::debug_color`], and [`TextLayout::trace_color`].
///
/// # Timestamps and Source Location
///
/// Timestamps default to [`TimeZone::system`] and can be overridden with [`TextLayout::timezone`]
/// or [`TextLayout::timestamp_format`]. Source location segments can be hidden with
/// [`TextLayout::no_module_path`] and [`TextLayout::no_file`], and are omitted automatically when
/// unset on [`Record`].
///
/// # Examples
///
/// ```
/// use logforth_layout_text::TextLayout;
///
/// let layout = TextLayout::new();
/// ```
#[derive(Debug, Clone)]
pub struct TextLayout {
    colors: LevelColor,
    no_color: bool,
    no_module_path: bool,
    no_file: bool,
    timezone: TimeZone,
    timestamp_format: Option<fn(Timestamp, &TimeZone) -> String>,
}

impl Default for TextLayout {
    fn default() -> Self {
        Self::new()
    }
}

impl TextLayout {
    /// Creates a new [`TextLayout`] using the system timezone and default severity colors.
    pub fn new() -> Self {
        Self {
            colors: LevelColor::default(),
            no_color: false,
            no_module_path: false,
            no_file: false,
            timezone: TimeZone::system(),
            timestamp_format: None,
        }
    }

    /// Sets the foreground color for fatal levels (`Fatal`..=`Fatal4`). Defaults to bright red.
    ///
    /// Has no effect if [`TextLayout::no_color`] is set.
    pub fn fatal_color(mut self, color: Color) -> Self {
        self.colors.fatal = color;
        self
    }

    /// Sets the foreground color for error levels (`Error`..=`Error4`). Defaults to red.
    ///
    /// Has no effect if [`TextLayout::no_color`] is set.
    pub fn error_color(mut self, color: Color) -> Self {
        self.colors.error = color;
        self
    }

    /// Sets the foreground color for warn levels (`Warn`..=`Warn4`). Defaults to yellow.
    ///
    /// Has no effect if [`TextLayout::no_color`] is set.
    pub fn warn_color(mut self, color: Color) -> Self {
        self.colors.warn = color;
        self
    }

    /// Sets the foreground color for info levels (`Info`..=`Info4`). Defaults to green.
    ///
    /// Has no effect if [`TextLayout::no_color`] is set.
    pub fn info_color(mut self, color: Color) -> Self {
        self.colors.info = color;
        self
    }

    /// Sets the foreground color for debug levels (`Debug`..=`Debug4`). Defaults to blue.
    ///
    /// Has no effect if [`TextLayout::no_color`] is set.
    pub fn debug_color(mut self, color: Color) -> Self {
        self.colors.debug = color;
        self
    }

    /// Sets the foreground color for trace levels (`Trace`..=`Trace4`). Defaults to magenta.
    ///
    /// Has no effect if [`TextLayout::no_color`] is set.
    pub fn trace_color(mut self, color: Color) -> Self {
        self.colors.trace = color;
        self
    }

    /// Disables ANSI coloring of the log level.
    pub fn no_color(mut self) -> Self {
        self.no_color = true;
        self
    }

    /// Omits the module path from formatted records.
    pub fn no_module_path(mut self) -> Self {
        self.no_module_path = true;
        self
    }

    /// Omits the source filename and line number from formatted records.
    pub fn no_file(mut self) -> Self {
        self.no_file = true;
        self
    }

    /// Sets the timezone used to format record timestamps.
    ///
    /// Defaults to [`TimeZone::system`] if not set.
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
        self.timezone = tz;
        self
    }

    /// Sets a user-defined timestamp format function.
    ///
    /// Defaults to formatting the timestamp with offset as ISO 8601 with microsecond precision.
    /// For custom format specifiers, see [`jiff::fmt::strtime`].
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_layout_text::TextLayout;
    /// use logforth_layout_text::jiff::Timestamp;
    /// use logforth_layout_text::jiff::tz::TimeZone;
    ///
    /// // Equivalent to the default timestamp format:
    /// let layout = TextLayout::new()
    ///     .timestamp_format(|ts, tz| format!("{:.6}", ts.display_with_offset(tz.to_offset(ts))));
    /// ```
    pub fn timestamp_format(mut self, format: fn(Timestamp, &TimeZone) -> String) -> Self {
        self.timestamp_format = Some(format);
        self
    }

    fn format_record_level(&self, level: Level) -> ColoredString {
        self.colors.colorize_record_level(self.no_color, level)
    }
}

impl Layout for TextLayout {
    fn format(
        &self,
        record: &Record,
        diags: &dyn Diagnostic,
        buf: &mut Vec<u8>,
    ) -> Result<(), Error> {
        let ts = Timestamp::try_from(record.time())
            .map_err(|err| Error::new("invalid record timestamp").with_source(err))?;
        if let Some(format) = self.timestamp_format {
            buf.extend_from_slice(format(ts, &self.timezone).as_bytes());
        } else {
            let offset = self.timezone.to_offset(ts);
            write!(buf, "{:.6}", ts.display_with_offset(offset)).unwrap();
        }

        let level = self.format_record_level(record.level());
        write!(buf, " {level:>6}").unwrap();

        if !self.no_module_path
            && let Some(module_path) = record.module_path()
        {
            write!(buf, " {module_path}:").unwrap();
        }

        if !self.no_file
            && let Some(file) = record.filename()
        {
            let line = record.line().unwrap_or_default();
            write!(buf, " {file}:{line}").unwrap();
        }

        let message = record.payload();
        write!(buf, " {message}").unwrap();

        let mut visit = |key: KeyView, value: ValueView| {
            write!(buf, " {key}={value}").unwrap();
            Ok(())
        };
        record.key_values().visit(&mut visit)?;
        diags.visit(&mut visit)
    }
}

/// Colors for different log levels.
#[derive(Debug, Clone)]
struct LevelColor {
    /// Color for fatal level logs.
    fatal: Color,
    /// Color for error level logs.
    error: Color,
    /// Color for warning level logs.
    warn: Color,
    /// Color for info level logs.
    info: Color,
    /// Color for debug level logs.
    debug: Color,
    /// Color for trace level logs.
    trace: Color,
}

impl Default for LevelColor {
    fn default() -> Self {
        Self {
            fatal: Color::BrightRed,
            error: Color::Red,
            warn: Color::Yellow,
            info: Color::Green,
            debug: Color::Blue,
            trace: Color::Magenta,
        }
    }
}

impl LevelColor {
    /// Colorize the log level.
    fn colorize_record_level(&self, no_color: bool, level: Level) -> ColoredString {
        if no_color {
            ColoredString::from(level.name())
        } else {
            let color = match level {
                Level::Fatal | Level::Fatal2 | Level::Fatal3 | Level::Fatal4 => self.fatal,
                Level::Error | Level::Error2 | Level::Error3 | Level::Error4 => self.error,
                Level::Warn | Level::Warn2 | Level::Warn3 | Level::Warn4 => self.warn,
                Level::Info | Level::Info2 | Level::Info3 | Level::Info4 => self.info,
                Level::Debug | Level::Debug2 | Level::Debug3 | Level::Debug4 => self.debug,
                Level::Trace | Level::Trace2 | Level::Trace3 | Level::Trace4 => self.trace,
            };
            ColoredString::from(level.name()).color(color)
        }
    }
}
