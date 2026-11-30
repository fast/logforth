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

//! How to dynamically enable `DEBUG` logs for flagged requests while keeping `INFO` globally?
//!
//! Register a custom `Filter` ahead of `LevelFilter::MoreSevereEqual(Level::Info)`. Returning
//! `FilterResult::Accept` from `filter_level` keeps `DEBUG` active in the logger's precomputed
//! level mask, and returning `FilterResult::Accept` from `filter` when a request diagnostic flag
//! is set bypasses the downstream `INFO` filter; returning `FilterResult::Neutral` defers all
//! other traffic to `LevelFilter`.

use logforth::Diagnostic;
use logforth::Logger;
use logforth::append::Stdout;
use logforth::diagnostic::ThreadLocalDiagnostic;
use logforth::filter::Filter;
use logforth::filter::FilterResult;
use logforth::kv::KeyView;
use logforth::kv::ValueView;
use logforth::layout::TextLayout;
use logforth::record::Level;
use logforth::record::LevelFilter;
use logforth::record::Record;

#[derive(Debug)]
struct DebugRequestFilter;

impl Filter for DebugRequestFilter {
    fn filter_level(&self, level: Level) -> FilterResult {
        if level >= Level::Debug {
            FilterResult::Accept
        } else {
            FilterResult::Neutral
        }
    }

    fn filter(&self, record: &Record, diags: &dyn Diagnostic) -> FilterResult {
        let mut debug_enabled = false;
        let _ = diags.visit(&mut |key: KeyView, value: ValueView| {
            if key.as_str() == "debug" && value.to_bool() == Some(true) {
                debug_enabled = true;
            }
            Ok(())
        });
        if debug_enabled && record.level() >= Level::Debug {
            FilterResult::Accept
        } else {
            FilterResult::Neutral
        }
    }
}

fn handle_checkout(logger: &Logger, order_id: &str) {
    logforth::debug!(logger, ["order_id" = order_id], "Checking inventory");
    logforth::info!(logger, ["order_id" = order_id], "Checkout completed");
}

fn main() {
    let logger = logforth::builder()
        .dispatch(|d| {
            d.filter(DebugRequestFilter)
                .filter(LevelFilter::MoreSevereEqual(Level::Info))
                .diagnostic(ThreadLocalDiagnostic::new())
                .append(Stdout::new().with_layout(TextLayout::new().no_color().utc()))
        })
        .build();

    handle_checkout(&logger, "ord-100");
    {
        let _debug = ThreadLocalDiagnostic::scope([("debug", true)]);
        handle_checkout(&logger, "ord-101");
    }
    logger.flush();
}
