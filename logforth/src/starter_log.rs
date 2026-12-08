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
//! [`stdout`], [`stderr`], or [`testing`] for single-sink setups driven by `RUST_LOG`, or import
//! [`LogStarterExt`] to call `.install()` / `.try_install()` directly on a [`LoggerBuilder`] or
//! [`Logger`] constructed via [`builder`].

use logforth_bridge_log::LogBridge;

use crate::DispatchBuilder;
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
/// logforth::builder()
///     .dispatch(|d| d.append(append::Stderr::default()))
///     .install();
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
enum StarterSink {
    Stdout(append::Stdout),
    Stderr(append::Stderr),
    Testing(append::Testing),
}

impl StarterSink {
    fn default_color(&self) -> bool {
        match self {
            Self::Stdout(_) => color::stdout(),
            Self::Stderr(_) => color::stderr(),
            Self::Testing(_) => color::stdout() && color::stderr(),
        }
    }

    fn append_to(self, d: DispatchBuilder, layout: impl Layout) -> DispatchBuilder {
        match self {
            Self::Stdout(a) => d.append(a.with_layout(layout)),
            Self::Stderr(a) => d.append(a.with_layout(layout)),
            Self::Testing(a) => d.append(a.with_layout(layout)),
        }
    }
}

/// Creates a starter preset writing to [`append::Stdout`] and respecting `RUST_LOG`.
///
/// # Examples
///
/// ```
/// logforth::starter_log::stdout().install();
/// log::error!("This error will be logged to stdout.");
/// ```
pub fn stdout() -> LogStarter {
    LogStarter::new(StarterSink::Stdout(append::Stdout::default()))
}

/// Creates a starter preset writing to [`append::Stderr`] and respecting `RUST_LOG`.
///
/// # Examples
///
/// ```
/// logforth::starter_log::stderr().install();
/// log::error!("This error will be logged to stderr.");
/// ```
pub fn stderr() -> LogStarter {
    LogStarter::new(StarterSink::Stderr(append::Stderr::default()))
}

/// Creates a starter preset writing to [`append::Testing`] and respecting `RUST_LOG`.
///
/// # Examples
///
/// ```
/// logforth::starter_log::testing().install();
/// log::error!("This error will be logged to stderr and respect test output capture.");
/// ```
pub fn testing() -> LogStarter {
    LogStarter::new(StarterSink::Testing(append::Testing::default()))
}

/// A single-sink preset builder for installing Logforth into the [`log`] facade.
///
/// Uses [`RustLogFilterBuilder::from_default_env`] to read `RUST_LOG`, defaulting to `Error` when
/// unset, and reports logging errors through [`StderrErrorSink`][crate::error::StderrErrorSink].
///
/// The default [`TextLayout`] uses [`color::stdout`] for [`stdout`] and [`color::stderr`] for
/// [`stderr`]. When neither `NO_COLOR` nor `CLICOLOR_FORCE` decides the outcome, [`testing`]
/// requires both streams to be terminals for coloring. [`LogStarter::layout`] replaces this
/// layout as-is.
#[derive(Debug)]
pub struct LogStarter {
    sink: StarterSink,
    filter: Option<Box<dyn Filter>>,
    layout: Option<Box<dyn Layout>>,
    builder: LoggerBuilder,
}

impl LogStarter {
    fn new(sink: StarterSink) -> Self {
        Self {
            sink,
            filter: None,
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
    /// ```
    /// # use logforth::layout::PlainTextLayout;
    /// logforth::starter_log::stderr()
    ///     .layout(PlainTextLayout::default())
    ///     .install();
    /// log::error!("This error will be logged to stderr.");
    /// ```
    pub fn layout(mut self, layout: impl Layout) -> Self {
        self.layout = Some(Box::new(layout));
        self
    }

    /// Overrides the default `RUST_LOG` filter for the preset appender.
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
        self.filter = Some(Box::new(filter));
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
    /// ```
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
    /// ```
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
    /// ```
    /// let logger = logforth::starter_log::stdout().try_build()?;
    /// # Ok::<(), logforth::error::Error>(())
    /// ```
    pub fn try_build(self) -> Result<Logger, Error> {
        let Self {
            sink,
            filter,
            layout,
            builder,
        } = self;

        let append = |d| match layout {
            Some(layout) => sink.append_to(d, layout),
            None => {
                let layout = TextLayout::new().color(sink.default_color());
                sink.append_to(d, layout)
            }
        };
        let builder = match filter {
            Some(filter) => builder.dispatch(|d| append(d.filter(filter))),
            None => {
                let filter = RustLogFilterBuilder::from_default_env()?.build();
                builder.dispatch(|d| append(d.filter(filter)))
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
    /// ```
    /// use logforth::starter_log::LogStarterExt;
    ///
    /// let logger = logforth::starter_log::stdout().build();
    /// logger.install();
    /// ```
    pub fn build(self) -> Logger {
        self.try_build().expect("failed to build starter logger")
    }
}
