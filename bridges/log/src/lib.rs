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

//! [`LogBridge`] adapts a [`Logger`] to [`log::Log`], forwarding records from the [`log`] facade
//! into a Logforth pipeline.
//!
//! Most applications do **not** need to depend on `logforth-bridge-log` or construct [`LogBridge`]
//! directly. Prefer the [`logforth`](https://docs.rs/logforth/0.31.0/logforth/) facade crate with
//! the `starter-log` feature.
//! Its [`logforth::starter_log`] module provides `RUST_LOG`-driven presets (`stdout()`,
//! `stderr()`, and `testing()`) and adds `.install()` and `.try_install()` directly to
//! `LoggerBuilder` and `Logger`.
//!
//! Use `logforth-bridge-log` when composing split `logforth-*` crates on top of `logforth-core`
//! without the `logforth` facade, or when passing an explicit [`LogBridge`] to
//! `log::info!(logger: bridge, ...)`.
//!
//! The crate re-exports `log` at `logforth_bridge_log::log`, so callers can use
//! [`log::LevelFilter`] and related types without adding a separate dependency.
//!
//! [`logforth::starter_log`]: https://docs.rs/logforth/0.31.0/logforth/starter_log/index.html
//!
//! # Mapping semantics
//!
//! | [`log::Level`] | [`Level`]      |
//! | :------------- | :------------- |
//! | `Error`        | `Error`        |
//! | `Warn`         | `Warn`         |
//! | `Info`         | `Info`         |
//! | `Debug`        | `Debug`        |
//! | `Trace`        | `Trace`        |
//!
//! - **Filtering**. `Log::enabled` performs a conservative [`Logger::enabled`] level check. Each
//!   dispatch branch handles module/target prefix and diagnostic filtering.
//! - **Target overrides**. When `record.target()` differs from `record.module_path()`,
//!   [`LogBridge`] prepends the `"logforth.log_target"` field so `logforth-filter-rustlog` matches
//!   explicit `target: "..."` overrides while preserving `Record::module_path()`.
//! - **Source location**. [`log::Record`] carries `module_path`, `file`, and `line` without a
//!   column number, so [`Record::column()`](logforth_core::record::Record::column) returns `None`
//!   for bridged records. `PlainTextLayout`, `TextLayout`, and `LogfmtLayout` render the missing
//!   column as `:0` when displaying the file location. `JsonLayout` and `OpentelemetryLog` omit the
//!   `"column"` field.
//! - **Structured [`log::kv`]**. The bridge forwards primitives and borrowed strings without
//!   per-field heap allocations. The optional `serde` Cargo feature preserves nested maps, lists,
//!   byte buffers, and enum variants captured via `:serde`. Without it, those values fall back to
//!   `Display` formatting.
//!
//! # Examples
//!
//! ```no_run
//! use logforth_bridge_log::LogBridge;
//! use logforth_core::append::Stderr;
//!
//! let logger = logforth_core::builder()
//!     .dispatch(|d| d.append(Stderr::default()))
//!     .build();
//! LogBridge::new(logger).try_install()?;
//! log::info!("listening");
//! # Ok::<(), logforth_core::Error>(())
//! ```
//!
//! To use `log::info!(logger: bridge, ...)` without installing a global logger, also raise the
//! process-wide [`log::max_level()`] (default `Off`), for example with
//! `log::set_max_level(log::max_level().max(bridge.max_level()))`.

pub extern crate log;

use logforth_core::Error;
use logforth_core::Logger;
use logforth_core::kv::Key;
use logforth_core::kv::KeyValues;
use logforth_core::kv::Value;
use logforth_core::record::Level;

// Keep synchronized with "Appendix: Key-Value Naming Conventions" in DESIGN.md.
const KEY_LOG_TARGET: &str = "logforth.log_target";

/// Adapter to use a [`Logger`] instance as a `log` crate logger.
#[derive(Debug, Clone, Default)]
pub struct LogBridge {
    logger: Logger,
}

impl LogBridge {
    /// Creates a new [`LogBridge`] wrapping `logger`.
    pub const fn new(logger: Logger) -> Self {
        Self { logger }
    }

    /// Returns a reference to the wrapped logger.
    pub const fn logger(&self) -> &Logger {
        &self.logger
    }

    /// Consumes the bridge and returns the wrapped logger.
    pub fn into_logger(self) -> Logger {
        self.logger
    }

    /// Returns the maximum [`log::LevelFilter`] enabled by the underlying [`Logger`].
    pub fn max_level(&self) -> log::LevelFilter {
        if self.logger.enabled(Level::Trace) {
            log::LevelFilter::Trace
        } else if self.logger.enabled(Level::Debug) {
            log::LevelFilter::Debug
        } else if self.logger.enabled(Level::Info) {
            log::LevelFilter::Info
        } else if self.logger.enabled(Level::Warn) {
            log::LevelFilter::Warn
        } else if self.logger.enabled(Level::Error) {
            log::LevelFilter::Error
        } else {
            log::LevelFilter::Off
        }
    }

    /// Installs the bridge as the global [`log`] logger and sets the maximum level.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] wrapping [`log::SetLoggerError`] if a global [`log`] logger has
    /// already been set. In that case, [`log::max_level()`] is unchanged.
    pub fn try_install(self) -> Result<(), Error> {
        let max_level = self.max_level();
        log::set_boxed_logger(Box::new(self))
            .map_err(|err| Error::new("failed to set global log logger").with_source(err))?;
        log::set_max_level(max_level);
        Ok(())
    }

    /// Installs the bridge as the global [`log`] logger and sets the maximum level.
    ///
    /// # Panics
    ///
    /// Panics if a global [`log`] logger has already been set.
    pub fn install(self) {
        self.try_install()
            .expect("failed to install global log logger");
    }

    fn forward_log(&self, record: &log::Record) {
        let level = level_to_level(record.level());
        if !self.logger.enabled(level) {
            return;
        }

        let custom_target =
            (record.target() != record.module_path().unwrap_or("")).then_some(record.target());

        // basic fields
        let mut builder = logforth_core::record::RecordBuilder::new()
            .level(level)
            .line(record.line());

        // optional static fields
        builder = if let Some(module_path) = record.module_path_static() {
            builder.module_path_static(module_path)
        } else {
            builder.module_path(record.module_path())
        };
        builder = if let Some(file) = record.file_static() {
            builder.file_static(file)
        } else {
            builder.file(record.file())
        };

        // payload
        builder = builder.payload(*record.args());

        let collector = kv::KvCollector::collect(record.key_values(), custom_target);
        let owned_keys = collector.owned_keys;
        let owned_values = collector.owned_values;
        let mut kvs = collector.kvs;
        if kvs.is_empty() {
            if let Some(target) = custom_target {
                let fields = [(Key::new(KEY_LOG_TARGET), Value::str(target))];
                builder = builder.key_values(KeyValues::from(fields.as_slice()));
                self.logger.log(&builder.build());
            } else {
                self.logger.log(&builder.build());
            }
            return;
        }

        for (idx, key) in &owned_keys {
            kvs[*idx].0 = Key::borrowed(key.as_str());
        }
        for (idx, value) in &owned_values {
            kvs[*idx].1 = Value::owned(value);
        }
        builder = builder.key_values(KeyValues::from(kvs.as_slice()));
        self.logger.log(&builder.build());
    }
}

impl From<Logger> for LogBridge {
    fn from(logger: Logger) -> Self {
        Self::new(logger)
    }
}

impl log::Log for LogBridge {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        self.logger.enabled(level_to_level(metadata.level()))
    }

    fn log(&self, record: &log::Record) {
        self.forward_log(record);
    }

    fn flush(&self) {
        self.logger.flush();
    }
}

fn level_to_level(level: log::Level) -> Level {
    match level {
        log::Level::Error => Level::Error,
        log::Level::Warn => Level::Warn,
        log::Level::Info => Level::Info,
        log::Level::Debug => Level::Debug,
        log::Level::Trace => Level::Trace,
    }
}

mod kv {
    use std::fmt::Write as _;

    use logforth_core::kv::Key;
    use logforth_core::kv::Value;
    use logforth_core::kv::ValueOwned;
    #[cfg(feature = "serde")]
    use logforth_core::kv::ValueSerde;

    use crate::KEY_LOG_TARGET;

    pub struct KvCollector<'a> {
        custom_target: Option<&'a str>,
        pub kvs: Vec<(Key<'a>, Value<'a>)>,
        pub owned_keys: Vec<(usize, String)>,
        pub owned_values: Vec<(usize, ValueOwned)>,
    }

    impl<'a> KvCollector<'a> {
        pub fn collect(source: &'a dyn log::kv::Source, custom_target: Option<&'a str>) -> Self {
            let mut collector = Self {
                custom_target,
                kvs: Vec::new(),
                owned_keys: Vec::new(),
                owned_values: Vec::new(),
            };
            let _ = log::kv::Source::visit(source, &mut collector);
            collector
        }
    }

    impl<'a> log::kv::VisitSource<'a> for KvCollector<'a> {
        fn visit_pair(
            &mut self,
            key: log::kv::Key<'a>,
            value: log::kv::Value<'a>,
        ) -> Result<(), log::kv::Error> {
            if let Some(target) = self.custom_target.take() {
                self.kvs
                    .push((Key::new(KEY_LOG_TARGET), Value::str(target)));
            }

            let idx = self.kvs.len();
            let key = if let Some(k) = key.to_static_str() {
                Key::new(k)
            } else if let Some(k) = key.to_borrowed_str() {
                Key::borrowed(k)
            } else {
                self.owned_keys.push((idx, key.as_str().to_owned()));
                Key::new("")
            };
            let value = match value_to_value(value) {
                MaybeOwnedValue::Borrowed(v) => v,
                MaybeOwnedValue::Owned(v) => {
                    self.owned_values.push((idx, v));
                    Value::none()
                }
            };
            self.kvs.push((key, value));
            Ok(())
        }
    }

    enum MaybeOwnedValue<'a> {
        Borrowed(Value<'a>),
        Owned(ValueOwned),
    }

    fn value_to_value(value: log::kv::Value) -> MaybeOwnedValue {
        struct ValueVisitor<'a>(MaybeOwnedValue<'a>);

        impl<'a> log::kv::VisitValue<'a> for ValueVisitor<'a> {
            fn visit_any(&mut self, value: log::kv::Value) -> Result<(), log::kv::Error> {
                #[cfg(feature = "serde")]
                let owned = ValueSerde::new(&value).into_owned();
                #[cfg(not(feature = "serde"))]
                let owned = {
                    let mut buf = String::new();
                    match write!(&mut buf, "{value}") {
                        Ok(()) => ValueOwned::str(buf),
                        Err(_) => ValueOwned::str("<fmt error>"),
                    }
                };
                self.0 = MaybeOwnedValue::Owned(owned);
                Ok(())
            }

            fn visit_null(&mut self) -> Result<(), log::kv::Error> {
                self.0 = MaybeOwnedValue::Borrowed(Value::none());
                Ok(())
            }

            fn visit_u64(&mut self, value: u64) -> Result<(), log::kv::Error> {
                self.0 = MaybeOwnedValue::Borrowed(Value::u64(value));
                Ok(())
            }

            fn visit_i64(&mut self, value: i64) -> Result<(), log::kv::Error> {
                self.0 = MaybeOwnedValue::Borrowed(Value::i64(value));
                Ok(())
            }

            fn visit_u128(&mut self, value: u128) -> Result<(), log::kv::Error> {
                self.0 = MaybeOwnedValue::Borrowed(Value::u128(value));
                Ok(())
            }

            fn visit_i128(&mut self, value: i128) -> Result<(), log::kv::Error> {
                self.0 = MaybeOwnedValue::Borrowed(Value::i128(value));
                Ok(())
            }

            fn visit_f64(&mut self, value: f64) -> Result<(), log::kv::Error> {
                self.0 = MaybeOwnedValue::Borrowed(Value::f64(value));
                Ok(())
            }

            fn visit_bool(&mut self, value: bool) -> Result<(), log::kv::Error> {
                self.0 = MaybeOwnedValue::Borrowed(Value::bool(value));
                Ok(())
            }

            fn visit_str(&mut self, value: &str) -> Result<(), log::kv::Error> {
                self.0 = MaybeOwnedValue::Owned(ValueOwned::str(value.to_owned()));
                Ok(())
            }

            fn visit_borrowed_str(&mut self, value: &'a str) -> Result<(), log::kv::Error> {
                self.0 = MaybeOwnedValue::Borrowed(Value::str(value));
                Ok(())
            }

            fn visit_char(&mut self, value: char) -> Result<(), log::kv::Error> {
                self.0 = MaybeOwnedValue::Borrowed(Value::char(value));
                Ok(())
            }
        }

        let mut visitor = ValueVisitor(MaybeOwnedValue::Borrowed(Value::none()));
        match value.visit(&mut visitor) {
            Ok(()) => visitor.0,
            Err(err) => {
                let mut buf = String::new();
                let value = match write!(&mut buf, "<kv error: {err}>") {
                    Ok(()) => ValueOwned::str(buf),
                    Err(_) => ValueOwned::str("<kv error>"),
                };
                MaybeOwnedValue::Owned(value)
            }
        }
    }

    #[cfg(all(test, not(feature = "serde")))]
    mod tests {
        use std::fmt;

        use super::*;

        #[test]
        fn display_values_render_text_or_a_formatting_error() {
            struct FailingDisplay;

            impl fmt::Display for FailingDisplay {
                fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
                    Err(fmt::Error)
                }
            }

            for (input, expected) in [
                (log::kv::Value::from_display(&"hello"), "hello"),
                (log::kv::Value::from_display(&FailingDisplay), "<fmt error>"),
            ] {
                let value = match value_to_value(input) {
                    MaybeOwnedValue::Owned(value) => value,
                    MaybeOwnedValue::Borrowed(value) => value.to_owned(),
                };
                assert_eq!(value.view().to_str(), Some(expected));
            }
        }
    }
}
