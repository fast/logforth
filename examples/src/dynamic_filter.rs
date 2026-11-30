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

//! Checkout normally logs at Info. A per-record or request-scoped flag also enables Debug.

use logforth::Diagnostic;
use logforth::Logger;
use logforth::append::Stdout;
use logforth::diagnostic::ThreadLocalDiagnostic;
use logforth::filter::Filter;
use logforth::filter::FilterResult;
use logforth::kv::KeyView;
use logforth::kv::ValueOwned;
use logforth::kv::ValueView;
use logforth::layout::TextLayout;
use logforth::record::Level;
use logforth::record::LevelFilter;
use logforth::record::Record;

#[derive(Debug)]
struct DebugFlagFilter;

impl Filter for DebugFlagFilter {
    fn filter_level(&self, level: Level) -> FilterResult {
        // Keep Debug in the logger's level mask until the request flag is available.
        if LevelFilter::MoreSevereEqual(Level::Debug).test(level) {
            FilterResult::Accept
        } else {
            FilterResult::Neutral
        }
    }

    fn filter(&self, record: &Record, diags: &dyn Diagnostic) -> FilterResult {
        if !LevelFilter::MoreSevereEqual(Level::Debug).test(record.level()) {
            return FilterResult::Neutral;
        }
        if record
            .key_values()
            .get("debug_trace")
            .and_then(|v| v.to_bool())
            == Some(true)
        {
            return FilterResult::Accept;
        }
        let mut flagged = false;
        let result = diags.visit(&mut |key: KeyView, value: ValueView| {
            if key.as_str() == "debug_trace" {
                flagged = value.to_bool() == Some(true);
            }
            Ok(())
        });
        if result.is_ok() && flagged {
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
            d.filter(DebugFlagFilter)
                .filter(LevelFilter::MoreSevereEqual(Level::Info))
                .diagnostic(ThreadLocalDiagnostic::new())
                .append(Stdout::new().with_layout(TextLayout::new().no_color().utc()))
        })
        .build();

    handle_checkout(&logger, "ord-100");
    {
        let _guard = ThreadLocalDiagnostic::scope([
            ("request_id", ValueOwned::from("req-debug-42")),
            ("debug_trace", ValueOwned::from(true)),
        ]);
        handle_checkout(&logger, "ord-101");
    }
    logger.flush();
}
