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

//! Composable, multi-dispatch structured logging for Rust.
//!
//! Logforth routes structured log events through explicit [`Logger`] pipelines built from
//! independent dispatch branches. Each branch pairs its own filtering and contextual diagnostics
//! with formatted streams or protocol-native destinations, without requiring a process-wide
//! singleton.
//!
//! Applications can emit typed key-value records directly through Logforth's native macros with
//! zero optional features enabled, or install Logforth as the global [`log`] backend to collect
//! records from the wider Rust ecosystem.
//!
//! # Getting started
//!
//! Native logging requires no optional features:
//!
//! ```shell
//! cargo add logforth
//! ```
//!
//! Build a [`Logger`] with one or more dispatch branches and emit structured events:
//!
//! ```
//! use logforth::append;
//! use logforth::filter::LevelFilter;
//! use logforth::record::Level;
//!
//! let logger = logforth::builder()
//!     .dispatch(|d| {
//!         d.filter(LevelFilter::MoreSevereEqual(Level::Error))
//!             .append(append::Stderr::default())
//!     })
//!     .dispatch(|d| {
//!         d.filter(LevelFilter::MoreSevereEqual(Level::Info))
//!             .append(append::Stdout::default())
//!     })
//!     .build();
//!
//! logforth::error!(logger, "error message");
//! logforth::info!(logger, ["port" = 8080, "tls" = true], "server started");
//! ```
//!
//! To also collect records emitted via the [`log`] facade, enable `starter-log` and install a
//! `RUST_LOG`-driven preset:
//!
//! ```no_run
//! # #[cfg(feature = "starter-log")]
//! # {
//! logforth::starter_log::stderr().install();
//! log::error!("request failed");
//! # }
//! ```
//!
//! # Modules
//!
//! | Module               | Purpose                                                         |
//! | :------------------- | :-------------------------------------------------------------- |
//! | [`record`]           | Log records, metadata, and severity levels.                     |
//! | [`kv`]               | Structured key-value fields.                                    |
//! | [`filter`]           | Filters that select records for a dispatch branch.              |
//! | [`diagnostic`]       | Context attached to records.                                    |
//! | [`layout`]           | Layouts that format records for output.                         |
//! | [`append`]           | Appenders that deliver records to destinations.                 |
//! | [`error`](mod@error) | Internal errors ([`Error`]) and their handlers ([`ErrorSink`]). |
//! | [`bridge`]           | Adapters for other logging frameworks.                          |
//! | `starter_log`        | Presets for the `log` facade (requires `starter-log`).          |
//!
//! The facade re-exports both the [`error`](mod@error) module and the [`error!`] logging macro.
//! Use [`error::StderrErrorSink`] to report internal errors or [`error::BlackHoleErrorSink`] to
//! discard them.
//!
//! # Feature flags
//!
//! | Feature            | Enables                                                                                    |
//! | :----------------- | :----------------------------------------------------------------------------------------- |
//! | `append-*`         | Additional log destinations and asynchronous dispatch.                                     |
//! | `layout-*`         | Additional output formats.                                                                 |
//! | `diagnostic-*`     | Diagnostic context from traces or task-local values.                                       |
//! | `filter-rustlog`   | Filtering with `RUST_LOG` directives.                                                      |
//! | `serde`            | `ValueOwned::from_serde`, `kv::serde`, and `serde::Serialize` for [`kv`].                  |
//! | `starter-log`      | Starter pack: `starter_log`, `bridge-log`, `filter-rustlog`, text/JSON, and `append-file`. |
//! | `bridge-log`       | `log` facade adapter (`LogBridge`).                                                        |
//! | `bridge-log-serde` | Structured `log/kv_serde` value bridging in `bridge-log`.                                  |
//!
//! [`log`]: https://docs.rs/log/0.4.31/log/

pub use logforth_core::DispatchBuilder;
pub use logforth_core::Logger;
pub use logforth_core::LoggerBuilder;
pub use logforth_core::append::Append;
pub use logforth_core::builder;
pub use logforth_core::debug;
pub use logforth_core::diagnostic::Diagnostic;
pub use logforth_core::error;
pub use logforth_core::error::Error;
pub use logforth_core::error::ErrorSink;
pub use logforth_core::fatal;
pub use logforth_core::filter::Filter;
pub use logforth_core::info;
pub use logforth_core::kv;
pub use logforth_core::layout::Layout;
pub use logforth_core::log;
pub use logforth_core::record;
pub use logforth_core::trace;
pub use logforth_core::warn;

/// Dispatch log records to various targets.
pub mod append {
    #[cfg(feature = "append-async")]
    pub use logforth_append_async as asynchronous; // `async` is a keyword
    #[cfg(feature = "append-async")]
    pub use logforth_append_async::Async;
    #[cfg(feature = "append-async")]
    pub use logforth_append_async::AsyncGuard;
    #[cfg(feature = "append-fastrace")]
    pub use logforth_append_fastrace as fastrace;
    #[cfg(feature = "append-fastrace")]
    pub use logforth_append_fastrace::FastraceEvent;
    #[cfg(feature = "append-file")]
    pub use logforth_append_file as file;
    #[cfg(feature = "append-file")]
    pub use logforth_append_file::File;
    #[cfg(all(unix, feature = "append-journald"))]
    pub use logforth_append_journald as journald;
    #[cfg(all(unix, feature = "append-journald"))]
    pub use logforth_append_journald::Journald;
    #[cfg(feature = "append-opentelemetry")]
    pub use logforth_append_opentelemetry as opentelemetry;
    #[cfg(feature = "append-opentelemetry")]
    pub use logforth_append_opentelemetry::OpentelemetryLog;
    #[cfg(feature = "append-syslog")]
    pub use logforth_append_syslog as syslog;
    #[cfg(all(unix, feature = "append-syslog"))]
    pub use logforth_append_syslog::PosixSyslog;
    #[cfg(feature = "append-syslog")]
    pub use logforth_append_syslog::SocketSyslog;
    pub use logforth_core::append::*;
}

/// Bridge logforth with other logging frameworks.
pub mod bridge {
    /// Bridge logforth with [`log`].
    ///
    /// [`log`]: https://docs.rs/log/0.4.31/log/
    #[cfg(feature = "bridge-log")]
    pub mod log {
        pub use logforth_bridge_log::*;
    }
}

/// Mapped Diagnostic Context (MDC).
pub mod diagnostic {
    pub use logforth_core::diagnostic::*;
    #[cfg(feature = "diagnostic-fastrace")]
    pub use logforth_diagnostic_fastrace as fastrace;
    #[cfg(feature = "diagnostic-fastrace")]
    pub use logforth_diagnostic_fastrace::FastraceDiagnostic;
    #[cfg(feature = "diagnostic-task-local")]
    pub use logforth_diagnostic_task_local as task_local;
    #[cfg(feature = "diagnostic-task-local")]
    pub use logforth_diagnostic_task_local::TaskLocalDiagnostic;
}

/// Filters for log records.
pub mod filter {
    pub use logforth_core::filter::*;
    #[cfg(feature = "filter-rustlog")]
    pub use logforth_filter_rustlog as rustlog;
    #[cfg(feature = "filter-rustlog")]
    pub use logforth_filter_rustlog::RustLogFilter;
}

/// Layouts for formatting log records.
pub mod layout {
    pub use logforth_core::layout::*;
    #[cfg(feature = "layout-google-cloud-logging")]
    pub use logforth_layout_google_cloud_logging as google_cloud_logging;
    #[cfg(feature = "layout-google-cloud-logging")]
    pub use logforth_layout_google_cloud_logging::GoogleCloudLoggingLayout;
    #[cfg(feature = "layout-json")]
    pub use logforth_layout_json as json;
    #[cfg(feature = "layout-json")]
    pub use logforth_layout_json::JsonLayout;
    #[cfg(feature = "layout-logfmt")]
    pub use logforth_layout_logfmt as logfmt;
    #[cfg(feature = "layout-logfmt")]
    pub use logforth_layout_logfmt::LogfmtLayout;
    #[cfg(feature = "layout-text")]
    pub use logforth_layout_text as text;
    #[cfg(feature = "layout-text")]
    pub use logforth_layout_text::TextLayout;
}

#[cfg(feature = "starter-log")]
pub mod starter_log;
