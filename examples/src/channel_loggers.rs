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

//! How to give each subsystem its own `Logger` channel and level over a shared appender?
//!
//! Build one `Arc<Stdout>` with a UTC text layout. Give each subsystem a `Logger` with its own
//! `LevelFilter` and `channel` context field. Pass each logger to its subsystem's constructor
//! without using global state or parsing `RUST_LOG`.

use std::sync::Arc;

use logforth::Logger;
use logforth::append::Stdout;
use logforth::context::ContextFields;
use logforth::filter::LevelFilter;
use logforth::layout::text::TextLayout;
use logforth::record::Level;

mod consensus {
    use logforth::Logger;

    pub struct Consensus {
        logger: Logger,
    }

    impl Consensus {
        pub fn new(logger: Logger) -> Self {
            Self { logger }
        }

        pub fn elect_leader(&self) {
            logforth::debug!(self.logger, "counting votes");
            logforth::info!(self.logger, "leader elected");
        }
    }
}

mod storage {
    use logforth::Logger;

    pub struct Storage {
        logger: Logger,
    }

    impl Storage {
        pub fn new(logger: Logger) -> Self {
            Self { logger }
        }

        pub fn checkpoint(&self) {
            logforth::debug!(self.logger, "writing dirty pages");
            logforth::info!(self.logger, "checkpoint complete");
        }
    }
}

mod heartbeat {
    use logforth::Logger;

    pub struct Heartbeat {
        logger: Logger,
    }

    impl Heartbeat {
        pub fn new(logger: Logger) -> Self {
            Self { logger }
        }

        pub fn probe_peer(&self) {
            logforth::debug!(self.logger, "sending heartbeat");
            logforth::info!(self.logger, "waiting for peer");
            logforth::warn!(self.logger, "peer missed heartbeat");
        }
    }
}

fn main() {
    let appender = Arc::new(Stdout::new().layout(TextLayout::new().utc()));
    let channel_logger = |channel: &'static str, level: Level| -> Logger {
        logforth::builder()
            .filter(LevelFilter::MoreSevereEqual(level))
            .context(ContextFields::new([("channel", channel)]))
            .append(Arc::clone(&appender))
            .build()
    };

    let consensus = consensus::Consensus::new(channel_logger("consensus", Level::Debug));
    let storage = storage::Storage::new(channel_logger("storage", Level::Info));
    let heartbeat = heartbeat::Heartbeat::new(channel_logger("heartbeat", Level::Warn));

    consensus.elect_leader();
    storage.checkpoint();
    heartbeat.probe_peer();
}
