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
//! `LevelHint::MayAccept` from `level_hint` keeps `DEBUG` in the logger's level mask.
//! For flagged requests, `filter` returns `FilterResult::Accept` to bypass the downstream
//! `INFO` threshold for records at `DEBUG` or above. Otherwise, `FilterResult::Neutral`
//! leaves the decision to `LevelFilter`.

use logforth::Logger;
use logforth::append::Stdout;
use logforth::context::Context;
use logforth::context::ThreadLocalContext;
use logforth::filter::Filter;
use logforth::filter::FilterResult;
use logforth::filter::LevelFilter;
use logforth::filter::LevelHint;
use logforth::kv::KeyView;
use logforth::kv::ValueView;
use logforth::layout::text::TextLayout;
use logforth::record::Level;
use logforth::record::Record;

#[derive(Debug)]
struct DebugRequestFilter;

impl Filter for DebugRequestFilter {
    fn level_hint(&self, level: Level) -> LevelHint {
        if level >= Level::Debug {
            LevelHint::MayAccept
        } else {
            LevelHint::MayDefer
        }
    }

    fn filter(&self, record: &Record, ctx: &dyn Context) -> FilterResult {
        let mut debug_enabled = false;
        let _ = ctx.visit(&mut |key: KeyView, value: ValueView| {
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
        .filter(DebugRequestFilter)
        .filter(LevelFilter::MoreSevereEqual(Level::Info))
        .context(ThreadLocalContext::new())
        .append(Stdout::new().with_layout(TextLayout::new().utc()))
        .build();

    handle_checkout(&logger, "ord-100");
    {
        let _debug = ThreadLocalContext::scope([("debug", true)]);
        handle_checkout(&logger, "ord-101");
    }
}
