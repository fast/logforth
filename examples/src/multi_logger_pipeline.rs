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

//! How to coordinate multiple channel `Logger`s over shared appenders with a shutdown guard?
//!
//! Build the appenders once, share `Clone` or `Arc` handles across channels, and return the
//! `AsyncGuard` to `main`. Dropping the guard when `main` exits drains pending records and joins
//! the worker thread after all subsystems finish.

use logforth::error::Error;

mod logging {
    use std::sync::Arc;
    use std::sync::OnceLock;

    use logforth::Logger;
    use logforth::append::Filtered;
    use logforth::append::Stderr;
    use logforth::append::Stdout;
    use logforth::append::asynchronous::Async;
    use logforth::append::asynchronous::AsyncBuilder;
    use logforth::append::asynchronous::AsyncGuard;
    use logforth::context::ContextFields;
    use logforth::error::Error;
    use logforth::filter::Filter;
    use logforth::filter::LevelFilter;
    use logforth::filter::rustlog::RustLogFilterBuilder;
    use logforth::layout::json::JsonLayout;
    use logforth::layout::text::TextLayout;
    use logforth::record::Level;

    struct Loggers {
        general: Logger,
        query: Logger,
        compaction: Logger,
    }

    static LOGGERS: OnceLock<Loggers> = OnceLock::new();
    static NOOP_LOGGER: Logger = Logger::noop();

    pub fn general_logger() -> &'static Logger {
        LOGGERS
            .get()
            .map_or(&NOOP_LOGGER, |loggers| &loggers.general)
    }

    pub fn query_logger() -> &'static Logger {
        LOGGERS.get().map_or(&NOOP_LOGGER, |loggers| &loggers.query)
    }

    pub fn compaction_logger() -> &'static Logger {
        LOGGERS
            .get()
            .map_or(&NOOP_LOGGER, |loggers| &loggers.compaction)
    }

    pub fn init() -> Result<AsyncGuard, Error> {
        fn channel_logger(
            channel: &'static str,
            json_filter: impl Filter,
            json_appender: &Async,
            alert_appender: &Arc<Stderr>,
        ) -> Logger {
            let context = ContextFields::new([("service", "warehouse"), ("channel", channel)]);
            logforth::builder()
                .context(context)
                .append(Filtered::new(json_appender.clone()).filter(json_filter))
                .append(
                    Filtered::new(alert_appender.clone())
                        .filter(LevelFilter::MoreSevereEqual(Level::Warn)),
                )
                .build()
        }

        if LOGGERS.get().is_some() {
            return Err(Error::new("loggers already initialized"));
        }

        // Construct each appender once: async JSON on stdout, warn+ alerts on stderr.
        let (json_appender, guard) = AsyncBuilder::new("example-json")
            .append(Stdout::new().layout(JsonLayout::new().utc()))
            .build()?;
        let alert_appender = Arc::new(Stderr::new().layout(TextLayout::new().utc()));
        let general_filter = RustLogFilterBuilder::from_default_env_or("info")?.build();
        LOGGERS
            .set(Loggers {
                general: channel_logger("general", general_filter, &json_appender, &alert_appender),
                query: channel_logger(
                    "query",
                    LevelFilter::MoreSevereEqual(Level::Debug),
                    &json_appender,
                    &alert_appender,
                ),
                compaction: channel_logger(
                    "compaction",
                    LevelFilter::MoreSevereEqual(Level::Info),
                    &json_appender,
                    &alert_appender,
                ),
            })
            .map_err(|_| Error::new("loggers already initialized"))?;
        Ok(guard)
    }
}

mod query_engine {
    use crate::logging::query_logger;

    pub fn execute(query_id: u64, sql: &str) {
        let logger = query_logger().with_fields([("query_id", query_id)]);
        logforth::debug!(logger, ["sql" = sql], "planning query");
        logforth::warn!(logger, ["sql" = sql, "elapsed_ms" = 1250], "slow query");
    }
}

mod compactor {
    use crate::logging::compaction_logger;

    pub fn run_cycle(table: &str) {
        logforth::info!(
            compaction_logger(),
            ["table" = table],
            "starting compaction"
        );
    }
}

fn main() -> Result<(), Error> {
    // Safe before `init()`: records are silently discarded.
    query_engine::execute(0, "SELECT 1");

    let _guard = logging::init()?;
    logforth::info!(logging::general_logger(), "warehouse started");
    query_engine::execute(1, "SELECT count(*) FROM orders");
    compactor::run_cycle("orders");
    Ok(())
}
