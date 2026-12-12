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

//! Composable structured logging pipelines for Rust.
//!
//! Emit structured events through a [`Logger`] handle. Filters and contexts on the logger
//! apply to every destination. To configure a single destination, wrap its appender with
//! [`append::Filtered`] or [`append::WithContext`].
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
//! This [`Logger`] writes events at Info and above to stdout and also writes errors and more
//! severe events to stderr.
//!
//! ```
//! use logforth::append;
//! use logforth::filter::LevelFilter;
//! use logforth::record::Level;
//!
//! let logger = logforth::builder()
//!     .append(
//!         append::Filtered::new(append::Stderr::new())
//!             .filter(LevelFilter::MoreSevereEqual(Level::Error)),
//!     )
//!     .append(
//!         append::Filtered::new(append::Stdout::new())
//!             .filter(LevelFilter::MoreSevereEqual(Level::Info)),
//!     )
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
//! | Module               | Purpose                                                                       |
//! | :------------------- | :---------------------------------------------------------------------------- |
//! | [`record`]           | Log records, metadata, and severity levels.                                   |
//! | [`kv`]               | Structured key-value fields.                                                  |
//! | [`filter`]           | Filters that select records for a pipeline or an appender.                    |
//! | [`context`]          | Context attached to records.                                                  |
//! | [`layout`]           | Layouts that format records for output.                                       |
//! | [`append`]           | Appenders that deliver records to destinations.                               |
//! | [`error`](mod@error) | Internal errors ([`error::Error`]) and their handlers ([`error::ErrorSink`]). |
//! | [`bridge`]           | Adapters for other logging frameworks.                                        |
//!
//! The facade re-exports both the [`error`](mod@error) module and the [`error!`] logging macro.
//! Use [`error::StderrErrorSink`] to report internal errors or [`error::BlackHoleErrorSink`] to
//! discard them.
//!
//! # Feature flags
//!
//! | Feature                       | Available APIs                                                                                         |
//! | :---------------------------- | :----------------------------------------------------------------------------------------------------- |
//! | `append-async`                | `append::asynchronous` (`Async`, `AsyncGuard`, `AsyncBuilder`)                                         |
//! | `append-fastrace`             | `append::fastrace` (`FastraceEvent`)                                                                   |
//! | `append-file`                 | `append::file` (`File`, `FileBuilder`)                                                                 |
//! | `append-journald`             | `append::journald` (`Journald`) on Unix                                                                |
//! | `append-opentelemetry`        | `append::opentelemetry` (`OpenTelemetryLog`, `MakeBody`, `MakeBodyLayout`)                             |
//! | `append-syslog`               | `append::syslog` (`SocketSyslog`, `PosixSyslog` on Unix)                                               |
//! | `layout-json`                 | `layout::json` (`JsonLayout`)                                                                          |
//! | `layout-logfmt`               | `layout::logfmt` (`LogfmtLayout`)                                                                      |
//! | `layout-text`                 | `layout::text` (`TextLayout`, `color`)                                                                 |
//! | `layout-google-cloud-logging` | `layout::google_cloud_logging` (`GoogleCloudLoggingLayout`)                                            |
//! | `context-task-local`          | `context::task_local` (`TaskLocalContext`, `FutureExt`)                                                |
//! | `context-fastrace`            | `context::fastrace` (`FastraceContext`)                                                                |
//! | `filter-rustlog`              | `filter::rustlog` (`RustLogFilter`, `RustLogFilterBuilder`)                                            |
//! | `bridge-log`                  | `bridge::log` (`LogBridge`)                                                                            |
//! | `bridge-log-serde`            | `bridge::log` (`LogBridge`) with structured `log/kv_serde` values                                      |
//! | `serde`                       | `kv::ValueOwned::from_serde`, `kv::serde`, and `serde::Serialize` for [`kv`]                           |
//! | `starter-log`                 | `starter_log` presets with the `log` bridge, `RUST_LOG` filter, text and JSON layouts, and file output |
//!
//! Enabling `starter-log` pulls in `layout-json` (and thus `logforth-core/serde` for native
//! `kv::serde`), but forwarding nested `log/kv_serde` values through `LogBridge` still requires
//! `bridge-log-serde`.
//!
//! [`log`]: https://docs.rs/log/0.4.35/log/

pub use logforth_core::Logger;
pub use logforth_core::LoggerBuilder;
pub use logforth_core::builder;
pub use logforth_core::debug;
pub use logforth_core::error;
pub use logforth_core::fatal;
pub use logforth_core::info;
pub use logforth_core::kv;
pub use logforth_core::log;
pub use logforth_core::record;
pub use logforth_core::trace;
pub use logforth_core::warn;

/// Sinks and combinators that deliver log records to output destinations.
pub mod append {
    #[cfg(feature = "append-async")]
    #[doc(inline)]
    pub use logforth_append_async as asynchronous; // `async` is a keyword
    #[cfg(feature = "append-fastrace")]
    #[doc(inline)]
    pub use logforth_append_fastrace as fastrace;
    #[cfg(feature = "append-file")]
    #[doc(inline)]
    pub use logforth_append_file as file;
    #[cfg(all(unix, feature = "append-journald"))]
    #[doc(inline)]
    pub use logforth_append_journald as journald;
    #[cfg(feature = "append-opentelemetry")]
    #[doc(inline)]
    pub use logforth_append_opentelemetry as opentelemetry;
    #[cfg(feature = "append-syslog")]
    #[doc(inline)]
    pub use logforth_append_syslog as syslog;
    pub use logforth_core::append::*;
}

/// Bridge logforth with other logging frameworks.
pub mod bridge {
    #[cfg(feature = "bridge-log")]
    #[doc(inline)]
    pub use logforth_bridge_log as log;
}

/// Context sources for log records.
pub mod context {
    #[cfg(feature = "context-fastrace")]
    #[doc(inline)]
    pub use logforth_context_fastrace as fastrace;
    #[cfg(feature = "context-task-local")]
    #[doc(inline)]
    pub use logforth_context_task_local as task_local;
    pub use logforth_core::context::*;
}

/// Filters for log records.
pub mod filter {
    pub use logforth_core::filter::*;
    #[cfg(feature = "filter-rustlog")]
    #[doc(inline)]
    pub use logforth_filter_rustlog as rustlog;
}

/// Layouts for formatting log records.
pub mod layout {
    pub use logforth_core::layout::*;
    #[cfg(feature = "layout-google-cloud-logging")]
    #[doc(inline)]
    pub use logforth_layout_google_cloud_logging as google_cloud_logging;
    #[cfg(feature = "layout-json")]
    #[doc(inline)]
    pub use logforth_layout_json as json;
    #[cfg(feature = "layout-logfmt")]
    #[doc(inline)]
    pub use logforth_layout_logfmt as logfmt;
    #[cfg(feature = "layout-text")]
    #[doc(inline)]
    pub use logforth_layout_text as text;
}

#[cfg(feature = "starter-log")]
pub mod starter_log;
