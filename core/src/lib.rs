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

//! Core pipeline primitives, structured records, and extension traits for Logforth.
//!
//! `logforth-core` defines the foundational contracts shared across the Logforth ecosystem with
//! zero mandatory third-party dependencies: explicit [`Logger`] channels,
//! [`Record`](record::Record) metadata and messages, [`kv`] structured fields, native logging
//! macros, and extension traits ([`clock::Clock`], [`filter::Filter`], [`context::Context`],
//! [`layout::Layout`], [`append::Append`], and [`error::ErrorSink`]).
//!
//! Native macros and `LogBridge` timestamp records at construction using [`Logger::clock`],
//! configured via [`LoggerBuilder::clock`]. [`record::RecordBuilder::build`] uses
//! [`clock::SystemClock`] unless [`record::RecordBuilder::time`] supplies a timestamp.
//!
//! Most applications can use the `logforth` facade crate, which re-exports this crate alongside
//! optional appender, layout, filter, context, and bridge crates. Depend on `logforth-core`
//! directly when implementing an extension trait, accepting an injected [`Logger`] in a library, or
//! assembling split `logforth-*` crates explicitly.
//!
//! # Getting started
//!
//! Configure pipeline-wide filters and contexts on [`LoggerBuilder`], then derive a handle
//! to attach request fields to every event it emits:
//!
//! ```
//! use logforth_core::Logger;
//! use logforth_core::LoggerBuilder;
//! use logforth_core::append;
//! use logforth_core::context::ThreadLocalContext;
//! use logforth_core::filter::LevelFilter;
//! use logforth_core::record::Level;
//!
//! let logger = LoggerBuilder::new()
//!     .filter(LevelFilter::MoreSevereEqual(Level::Info))
//!     .context(ThreadLocalContext::new())
//!     .append(append::Stderr::new())
//!     .build();
//!
//! let request = logger.with_fields([("request_id", "req-42")]);
//! logforth_core::info!(request, ["port" = 8080, "tls" = true], "server started");
//!
//! // Libraries can default to a zero-allocation no-op logger when none is supplied:
//! const NOOP: Logger = Logger::noop();
//! logforth_core::debug!(NOOP, "discarded without allocation");
//! ```
//!
//! # API map
//!
//! | Area        | Primary APIs                                                                                                                    | Purpose                                                                              |
//! | :---------- | :------------------------------------------------------------------------------------------------------------------------------ | :----------------------------------------------------------------------------------- |
//! | Pipeline    | [`Logger`], [`LoggerBuilder`], [`builder`]                                                                                      | Build a shared pipeline and derive handles with additional context.                  |
//! | Macros      | [`log!`], [`trace!`], [`debug!`], [`info!`], [`warn!`], [`error!`], [`fatal!`]                                                  | Emit structured key-values and/or a formatted message.                               |
//! | Records     | [`record::Record`], [`record::RecordBuilder`], [`record::RecordOwned`], [`record::Level`], [`record::LevelMask`]                | Represent borrowed log events, owned cross-thread snapshots, and 24 severities.      |
//! | Clock       | [`clock::Clock`], [`clock::SystemClock`]                                                                                        | Supply timestamps at record construction.                                           |
//! | Key-values  | [`kv::Key`], [`kv::Value`], [`kv::LogValue`], [`kv::ValueView`], [`kv::ValueOwned`], [`kv::Visitor`]                            | Capture borrowed or owned structured scalars, byte slices, lists, and maps.          |
//! | Filtering   | [`filter::Filter`], [`filter::FilterResult`], [`filter::LevelHint`], [`filter::LevelFilter`], [`append::Filtered`]              | Skip disabled levels before building a record and evaluate per-record filter chains. |
//! | Context     | [`context::Context`], [`context::ContextFields`], [`context::ThreadLocalContext`], [`context::TaskLocalContext`], [`append::WithContext`] | Enrich records with owned, thread-local, task-local, or composite key-values.        |
//! | Formatting  | [`layout::Layout`], [`layout::PlainTextLayout`]                                                                                 | Append formatted record bytes into reusable caller buffers without framing newlines. |
//! | Appending   | [`append::Append`], [`append::Stdout`], [`append::Stderr`], [`append::Testing`]                                                 | Deliver structured records or formatted byte streams to output destinations.         |
//! | Errors      | [`error::Error`], [`error::ErrorSink`], [`error::StderrErrorSink`], [`error::BlackHoleErrorSink`]                               | Propagate operational errors into best-effort terminal sinks without panic.          |
//!
//! The logging macros preserve string literal values in key-values across owned snapshots. Use
//! [`kv::Value::static_str`] to preserve a static string supplied by name.
//!
//! # Pipeline and safety contracts
//!
//! - **No ambient global state**: [`Logger`] is a cheap [`Clone`] handle over a shared pipeline;
//!   `logforth-core` installs no process-wide singleton.
//! - **DAG sharing**: [`clock::Clock`], [`filter::Filter`], [`context::Context`],
//!   [`layout::Layout`], [`append::Append`], and [`error::ErrorSink`] forward through `Box<T>`. Use
//!   `Arc<T>` or `&'static T` to share components across appenders or loggers. The default
//!   [`clock::SystemClock`] requires no shared state. [`context::Context`] also forwards through
//!   `&T` and `&mut T`. Implementations of [`append::Append`] and [`error::ErrorSink`] must never
//!   route log records back into their owning [`Logger`].
//! - **Non-panicking operational errors**: Runtime formatting and I/O failures return
//!   [`error::Error`] and route to the active [`error::ErrorSink`] rather than crashing the host
//!   application.

pub mod append;
pub mod clock;
pub mod context;
pub mod error;
pub mod filter;
pub mod kv;
pub mod layout;
pub mod record;

mod logger;
pub use self::logger::*;

mod macros;
#[doc(hidden)]
pub use self::macros::__private;

mod str;
