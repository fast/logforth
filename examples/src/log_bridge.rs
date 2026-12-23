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

//! How to route `log` crate records and native `logforth` events into one pipeline?
//!
//! Build a single `Logger`, clone it into `LogBridge::new(logger.clone()).try_install()` to
//! collect records from `log`-based dependencies, and continue passing `logger` to native
//! `logforth` macros. `RustLogFilter` matches event names (including custom `log` targets)
//! and source modules. The longest matching prefix wins. Equally long matches must both
//! permit the level. The `bridge-log-serde` feature preserves structured `log::kv` values.

use logforth::append::Stdout;
use logforth::bridge::log::LogBridge;
use logforth::error::Error;
use logforth::filter::LevelFilter;
use logforth::filter::rustlog::RustLogFilterBuilder;
use logforth::layout::logfmt::LogfmtLayout;
use logforth::record::Level;

mod http_pool {
    pub fn connect() {
        log::info!("checking out pooled connection");
        log::warn!("replacing stale connection");
    }
}

#[derive(serde::Serialize)]
struct QueryStats {
    rows: usize,
    elapsed_ms: u64,
}

fn main() -> Result<(), Error> {
    let filter = RustLogFilterBuilder::from_default_env_or("info")?
        .prefix(
            concat!(module_path!(), "::http_pool"),
            LevelFilter::MoreSevereEqual(Level::Warn),
        )
        .prefix("sql.query", LevelFilter::MoreSevereEqual(Level::Debug))
        .build();
    let logger = logforth::builder()
        .filter(filter)
        .append(Stdout::new().layout(LogfmtLayout::new().utc()))
        .build();
    LogBridge::new(logger.clone()).try_install()?;

    logforth::debug!(logger, name: "sql.query.start", "loading orders");
    http_pool::connect();
    let stats = QueryStats {
        rows: 12,
        elapsed_ms: 3,
    };
    log::debug!(target: "sql.query", stats:serde = stats; "query completed");

    Ok(())
}
