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

//! How to accept a `Logger` in a library without requiring a global logger?
//!
//! Store a `Logger` value on the library type and default to `Logger::noop()`, which drops records
//! with zero allocation when callers do not configure logging. Callers that want logs pass in
//! their own `Logger`, allowing separate instances in the same process to use independent filters,
//! diagnostics, and outputs.

use logforth::append::Stdout;
use logforth::diagnostic::StaticDiagnostic;
use logforth::layout::TextLayout;
use logforth::record::Level;
use logforth::record::LevelFilter;

mod http_client {
    use logforth::Logger;

    pub struct Client {
        logger: Logger,
    }

    impl Default for Client {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Client {
        pub const fn new() -> Self {
            Self {
                logger: Logger::noop(),
            }
        }

        pub fn with_logger(mut self, logger: Logger) -> Self {
            self.logger = logger;
            self
        }

        pub fn get(&self, path: &str) {
            logforth::debug!(self.logger, ["path" = path], "sending request");
            logforth::info!(
                self.logger,
                ["path" = path, "status" = 200],
                "request completed"
            );
        }
    }
}

fn main() {
    let silent = http_client::Client::new();
    silent.get("/healthz");

    let api_logger = logforth::builder()
        .dispatch(|d| {
            d.filter(LevelFilter::MoreSevereEqual(Level::Info))
                .diagnostic(StaticDiagnostic::new([("client", "api")]))
                .append(Stdout::new().with_layout(TextLayout::new().no_color().utc()))
        })
        .build();
    http_client::Client::new()
        .with_logger(api_logger.clone())
        .get("/v1/orders");

    let debug_logger = logforth::builder()
        .dispatch(|d| {
            d.filter(LevelFilter::MoreSevereEqual(Level::Debug))
                .diagnostic(StaticDiagnostic::new([("client", "debug")]))
                .append(Stdout::new().with_layout(TextLayout::new().no_color().utc()))
        })
        .build();
    http_client::Client::new()
        .with_logger(debug_logger.clone())
        .get("/v1/orders");

    api_logger.flush();
    debug_logger.flush();
}
