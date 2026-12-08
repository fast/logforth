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

//! How to coordinate multiple channel `Logger`s over shared sinks with a shutdown guard?
//!
//! Build the sinks once, share `Clone` or `Arc` handles across channels, and return the
//! `AsyncGuard` to `main`. Dropping the guard when `main` exits drains pending records and joins
//! the worker thread after all subsystems finish.

use logforth::error::Error;

mod logging {
    use std::sync::Arc;
    use std::sync::OnceLock;

    use logforth::Logger;
    use logforth::append::Stderr;
    use logforth::append::Stdout;
    use logforth::append::asynchronous::Async;
    use logforth::append::asynchronous::AsyncBuilder;
    use logforth::append::asynchronous::AsyncGuard;
    use logforth::diagnostic::StaticDiagnostic;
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
            json_sink: &Async,
            alert_sink: &Arc<Stderr>,
        ) -> Logger {
            let context = StaticDiagnostic::new([("service", "warehouse"), ("channel", channel)]);
            logforth::builder()
                .dispatch(|d| {
                    d.filter(json_filter)
                        .diagnostic(context.clone())
                        .append(json_sink.clone())
                })
                .dispatch(|d| {
                    d.filter(LevelFilter::MoreSevereEqual(Level::Warn))
                        .diagnostic(context)
                        .append(alert_sink.clone())
                })
                .build()
        }

        if LOGGERS.get().is_some() {
            return Err(Error::new("loggers already initialized"));
        }

        // Construct each physical sink once: async JSON on stdout, warn+ alerts on stderr.
        let (json_sink, guard) = AsyncBuilder::new("example-json")
            .append(Stdout::new().with_layout(JsonLayout::new().utc()))
            .build()?;
        let alert_sink = Arc::new(Stderr::new().with_layout(TextLayout::new().utc()));
        let general_filter = RustLogFilterBuilder::from_default_env_or("info")?.build();
        LOGGERS
            .set(Loggers {
                general: channel_logger("general", general_filter, &json_sink, &alert_sink),
                query: channel_logger(
                    "query",
                    LevelFilter::MoreSevereEqual(Level::Debug),
                    &json_sink,
                    &alert_sink,
                ),
                compaction: channel_logger(
                    "compaction",
                    LevelFilter::MoreSevereEqual(Level::Info),
                    &json_sink,
                    &alert_sink,
                ),
            })
            .map_err(|_| Error::new("loggers already initialized"))?;
        Ok(guard)
    }
}

mod query_engine {
    use crate::logging::query_logger;

    pub fn execute(sql: &str) {
        let logger = query_logger();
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
    query_engine::execute("SELECT 1");

    let _guard = logging::init()?;
    logforth::info!(logging::general_logger(), "warehouse started");
    query_engine::execute("SELECT count(*) FROM orders");
    compactor::run_cycle("orders");
    Ok(())
}
