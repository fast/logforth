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

//! A cache client accepts a caller-owned logger. Separate clients can use different filters,
//! diagnostics, and layouts, while worker threads can share a pipeline.

use std::collections::HashMap;
use std::thread;

use logforth::Logger;
use logforth::append::Stdout;
use logforth::diagnostic::StaticDiagnostic;
use logforth::layout::LogfmtLayout;
use logforth::layout::TextLayout;
use logforth::record::Level;
use logforth::record::LevelFilter;

struct CacheClientBuilder {
    logger: Logger,
}

impl Default for CacheClientBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl CacheClientBuilder {
    fn new() -> Self {
        Self {
            logger: Logger::noop(),
        }
    }

    fn logger(mut self, logger: Logger) -> Self {
        self.logger = logger;
        self
    }

    fn build(self) -> CacheClient {
        CacheClient {
            logger: self.logger,
            entries: HashMap::new(),
        }
    }
}

struct CacheClient {
    logger: Logger,
    entries: HashMap<u64, String>,
}

impl CacheClient {
    fn builder() -> CacheClientBuilder {
        CacheClientBuilder::new()
    }

    fn logger(&self) -> &Logger {
        &self.logger
    }

    fn insert(&mut self, key: u64, value: String) {
        self.entries.insert(key, value);
        logforth::info!(self.logger, ["key" = key], "cached entry");
    }

    fn get(&self, key: u64) -> Option<&str> {
        let entry = self.entries.get(&key);
        logforth::debug!(
            self.logger,
            ["key" = key, "hit" = entry.is_some()],
            "lookup"
        );
        entry.map(String::as_str)
    }
}

fn main() {
    let silent = CacheClient::builder().build();
    assert_eq!(silent.get(1), None);

    let orders_logger = logforth::builder()
        .dispatch(|d| {
            d.filter(LevelFilter::MoreSevereEqual(Level::Info))
                .diagnostic(StaticDiagnostic::new([("cache", "orders")]))
                .append(Stdout::new().with_layout(TextLayout::new().no_color().utc()))
        })
        .build();
    let sessions_logger = logforth::builder()
        .dispatch(|d| {
            d.filter(LevelFilter::MoreSevereEqual(Level::Debug))
                .diagnostic(StaticDiagnostic::new([("cache", "sessions")]))
                .append(Stdout::new().with_layout(LogfmtLayout::new().utc()))
        })
        .build();

    let mut orders = CacheClient::builder().logger(orders_logger.clone()).build();
    orders.insert(42, "shipped".into());
    assert_eq!(orders.get(42), Some("shipped"));

    let mut sessions = CacheClient::builder()
        .logger(sessions_logger.clone())
        .build();
    sessions.insert(7, "active".into());
    thread::scope(|scope| {
        for key in [7, 8] {
            let sessions = &sessions;
            let logger = sessions.logger().clone();
            scope.spawn(move || {
                if sessions.get(key).is_none() {
                    logforth::info!(logger, ["key" = key], "session requires renewal");
                }
            });
        }
    });

    orders_logger.flush();
    sessions_logger.flush();
}
