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

//! Starter presets and extension traits for installing Logforth as the global [`log`] logger.
//!
//! Enabling the `starter-log` Cargo feature provides a starter pack (`bridge-log`,
//! `filter-rustlog`, `layout-text`, `layout-json`, and `append-file`) alongside this module. Use
//! [`stdout`], [`stderr`], or [`testing`] for single-appender setups driven by `RUST_LOG`, or import
//! [`LogStarterExt`] to call `.install()` / `.try_install()` directly on a [`LoggerBuilder`] or
//! [`Logger`] constructed via [`builder`].

use logforth_bridge_log::LogBridge;

use crate::Logger;
use crate::LoggerBuilder;
use crate::append;
use crate::builder;
use crate::error::Error;
use crate::error::ErrorSink;
use crate::filter::Filter;
use crate::filter::rustlog::RustLogFilterBuilder;
use crate::layout::Layout;
use crate::layout::text::TextLayout;
use crate::layout::text::color;

mod sealed {
    pub trait Sealed {}
}

/// Extension trait for installing a Logforth [`Logger`], [`LoggerBuilder`], [`LogStarter`], or
/// [`LogBridge`] as the global [`log`] logger.
///
/// # Examples
///
/// ```
/// use logforth::append;
/// use logforth::starter_log::LogStarterExt;
///
/// logforth::builder().append(append::Stderr::new()).install();
/// ```
pub trait LogStarterExt: sealed::Sealed + Sized {
    /// Installs `self` as the global [`log`] logger and updates [`log::set_max_level`] from the
    /// active levels.
    ///
    /// # Errors
    ///
    /// Returns an error if a global [`log`] logger has already been set or if filter
    /// initialization fails.
    fn try_install(self) -> Result<(), Error>;

    /// Installs `self` as the global [`log`] logger and updates [`log::set_max_level`] from the
    /// active levels.
    ///
    /// # Panics
    ///
    /// Panics if [`Self::try_install`] returns an error.
    fn install(self) {
        self.try_install()
            .expect("failed to install global log logger");
    }
}

impl sealed::Sealed for LogBridge {}

impl LogStarterExt for LogBridge {
    fn try_install(self) -> Result<(), Error> {
        LogBridge::try_install(self)
    }
}

impl sealed::Sealed for Logger {}

impl LogStarterExt for Logger {
    fn try_install(self) -> Result<(), Error> {
        LogBridge::new(self).try_install()
    }
}

impl sealed::Sealed for LoggerBuilder {}

impl LogStarterExt for LoggerBuilder {
    fn try_install(self) -> Result<(), Error> {
        self.build().try_install()
    }
}

impl sealed::Sealed for LogStarter {}

impl LogStarterExt for LogStarter {
    fn try_install(self) -> Result<(), Error> {
        LogStarter::try_install(self)
    }
}

#[derive(Debug)]
enum StarterAppender {
    Stdout,
    Stderr,
    Testing,
}

impl StarterAppender {
    fn default_color(&self) -> bool {
        match self {
            Self::Stdout => color::stdout(),
            Self::Stderr => color::stderr(),
            Self::Testing => color::stdout() && color::stderr(),
        }
    }

    fn append_to(self, builder: LoggerBuilder, layout: impl Layout) -> LoggerBuilder {
        match self {
            Self::Stdout => builder.append(append::Stdout::default().layout(layout)),
            Self::Stderr => builder.append(append::Stderr::default().layout(layout)),
            Self::Testing => builder.append(append::Testing::default().layout(layout)),
        }
    }
}

/// Creates a starter preset writing to [`append::Stdout`] and respecting `RUST_LOG`.
///
/// # Examples
///
/// ```no_run
/// logforth::starter_log::stdout().install();
/// log::error!("This error will be logged to stdout.");
/// ```
pub fn stdout() -> LogStarter {
    LogStarter::new(StarterAppender::Stdout)
}

/// Creates a starter preset writing to [`append::Stderr`] and respecting `RUST_LOG`.
///
/// # Examples
///
/// ```no_run
/// logforth::starter_log::stderr().install();
/// log::error!("This error will be logged to stderr.");
/// ```
pub fn stderr() -> LogStarter {
    LogStarter::new(StarterAppender::Stderr)
}

/// Creates a starter preset writing to [`append::Testing`] and respecting `RUST_LOG`.
///
/// # Examples
///
/// ```no_run
/// logforth::starter_log::testing().install();
/// log::error!("This error will be logged to stderr and respect test output capture.");
/// ```
pub fn testing() -> LogStarter {
    LogStarter::new(StarterAppender::Testing)
}

/// A single-appender preset builder for installing Logforth into the [`log`] facade.
///
/// Uses [`RustLogFilterBuilder::from_default_env`] to read `RUST_LOG`, defaulting to `Error` when
/// unset, and reports logging errors through [`StderrErrorSink`][crate::error::StderrErrorSink].
///
/// The default [`TextLayout`] uses [`color::stdout`] for [`stdout`] and [`color::stderr`] for
/// [`stderr`]. When neither `NO_COLOR` nor `CLICOLOR_FORCE` decides the outcome, [`testing`]
/// requires both streams to be terminals for coloring. [`LogStarter::layout`] replaces this
/// layout as-is.
#[derive(Debug)]
#[must_use = "call `install` or `build` to finalize the starter logger"]
pub struct LogStarter {
    appender: StarterAppender,
    use_default_filter: bool,
    layout: Option<Box<dyn Layout>>,
    builder: LoggerBuilder,
}

impl LogStarter {
    fn new(appender: StarterAppender) -> Self {
        Self {
            appender,
            use_default_filter: true,
            layout: None,
            builder: builder(),
        }
    }

    /// Replaces the default [`TextLayout`] with the supplied layout as-is.
    ///
    /// The terminal and environment coloring rules of [`LogStarter`] apply only to its default
    /// layout.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # use logforth::layout::PlainTextLayout;
    /// logforth::starter_log::stderr()
    ///     .layout(PlainTextLayout::new())
    ///     .install();
    /// log::error!("This error will be logged to stderr.");
    /// ```
    pub fn layout(mut self, layout: impl Layout) -> Self {
        self.layout = Some(Box::new(layout));
        self
    }

    /// Adds a filter to the preset logger.
    ///
    /// The first call replaces the default `RUST_LOG` filter. Subsequent calls append filters
    /// to the chain in registration order.
    ///
    /// # Examples
    ///
    /// ```
    /// # use logforth::filter::LevelFilter;
    /// # use logforth::record::Level;
    /// logforth::starter_log::stdout()
    ///     .filter(LevelFilter::MoreSevereEqual(Level::Warn))
    ///     .install();
    /// log::info!("This info message will be ignored.");
    /// ```
    pub fn filter(mut self, filter: impl Filter) -> Self {
        self.builder = self.builder.filter(filter);
        self.use_default_filter = false;
        self
    }

    /// Configures the [`ErrorSink`] used when the preset appender fails to format or write.
    ///
    /// Defaults to [`StderrErrorSink`][crate::error::StderrErrorSink].
    pub fn error_sink(mut self, error_sink: impl ErrorSink) -> Self {
        self.builder = self.builder.error_sink(error_sink);
        self
    }

    /// Builds and installs the preset logger as the global [`log`] logger, updating
    /// [`log::set_max_level`] from the active levels.
    ///
    /// # Errors
    ///
    /// Returns an error if `RUST_LOG` is invalid (when using the default filter) or if a global
    /// [`log`] logger has already been installed.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// if let Err(err) = logforth::starter_log::stdout().try_install() {
    ///     eprintln!("failed to install logger: {err}");
    /// }
    /// ```
    pub fn try_install(self) -> Result<(), Error> {
        self.try_build()?.try_install()
    }

    /// Builds and installs the preset logger as the global [`log`] logger, updating
    /// [`log::set_max_level`] from the active levels.
    ///
    /// # Panics
    ///
    /// Panics if `RUST_LOG` is invalid (when using the default filter) or if a global [`log`]
    /// logger has already been installed.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// logforth::starter_log::stdout().install();
    /// ```
    pub fn install(self) {
        self.try_install()
            .expect("failed to install starter logger");
    }

    /// Builds the configured [`Logger`] without installing it globally.
    ///
    /// # Errors
    ///
    /// Returns an error if `RUST_LOG` is invalid when using the default filter.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// let logger = logforth::starter_log::stdout().try_build()?;
    /// # Ok::<(), logforth::error::Error>(())
    /// ```
    pub fn try_build(self) -> Result<Logger, Error> {
        let Self {
            appender,
            use_default_filter,
            layout,
            mut builder,
        } = self;

        if use_default_filter {
            builder = builder.filter(RustLogFilterBuilder::from_default_env()?.build());
        }
        let builder = match layout {
            Some(layout) => appender.append_to(builder, layout),
            None => {
                let layout = TextLayout::new().color(appender.default_color());
                appender.append_to(builder, layout)
            }
        };
        Ok(builder.build())
    }

    /// Builds the configured [`Logger`] without installing it globally.
    ///
    /// # Panics
    ///
    /// Panics if `RUST_LOG` is invalid when using the default filter.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use logforth::starter_log::LogStarterExt;
    ///
    /// let logger = logforth::starter_log::stdout().build();
    /// logger.install();
    /// ```
    pub fn build(self) -> Logger {
        self.try_build().expect("failed to build starter logger")
    }
}
