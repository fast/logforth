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

//! How to set default module log levels and override them with `RUST_LOG`?
//!
//! Pass one `Logger` to all modules without per-module globals. By default, consensus logs at
//! debug, heartbeat at warn, and storage uses the info fallback. When set, `RUST_LOG` replaces
//! the entire default specification passed to `RustLogFilterBuilder::from_default_env_or`.

use logforth::append::Stdout;
use logforth::error::Error;
use logforth::filter::rustlog::RustLogFilterBuilder;
use logforth::layout::text::TextLayout;

mod consensus {
    use logforth::Logger;

    pub fn elect_leader(logger: &Logger) {
        logforth::debug!(logger, "counting votes");
        logforth::info!(logger, "leader elected");
    }
}

mod storage {
    use logforth::Logger;

    pub fn checkpoint(logger: &Logger) {
        logforth::debug!(logger, "writing dirty pages");
        logforth::info!(logger, "checkpoint complete");
    }
}

mod heartbeat {
    use logforth::Logger;

    pub fn probe_peer(logger: &Logger) {
        logforth::debug!(logger, "sending heartbeat");
        logforth::info!(logger, "waiting for peer");
        logforth::warn!(logger, "peer missed heartbeat");
    }
}

fn main() -> Result<(), Error> {
    let filter = RustLogFilterBuilder::from_default_env_or(
        "info,rustlog_filter::consensus=debug,rustlog_filter::heartbeat=warn",
    )?
    .build();
    let logger = logforth::builder()
        .filter(filter)
        .append(Stdout::new().layout(TextLayout::new().utc()))
        .build();

    consensus::elect_leader(&logger);
    storage::checkpoint(&logger);
    heartbeat::probe_peer(&logger);
    Ok(())
}
