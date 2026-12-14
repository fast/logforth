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

//! How to give log records deterministic timestamps?
//!
//! Share a manual clock with the logger to control event time. Replayed events can supply
//! their original timestamps independently of the clock.

use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::time::Duration;
use std::time::SystemTime;

use logforth::append::Stdout;
use logforth::clock::Clock;
use logforth::layout::json::JsonLayout;
use logforth::record::RecordBuilder;

#[derive(Debug)]
struct ManualClock {
    millis: AtomicU64,
}

impl ManualClock {
    fn new(millis_since_epoch: u64) -> Self {
        Self {
            millis: AtomicU64::new(millis_since_epoch),
        }
    }

    fn advance(&self, elapsed: Duration) {
        let millis = u64::try_from(elapsed.as_millis()).unwrap();
        self.millis.fetch_add(millis, Ordering::Relaxed);
    }
}

impl Clock for ManualClock {
    fn now(&self) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_millis(self.millis.load(Ordering::Relaxed))
    }
}

fn main() {
    let clock = Arc::new(ManualClock::new(1_700_000_000_000));
    let logger = logforth::builder()
        .clock(clock.clone())
        .append(Stdout::new().layout(JsonLayout::new().utc()))
        .build();

    logforth::info!(logger, "Import started");

    clock.advance(Duration::from_millis(250));
    let record = RecordBuilder::new()
        .time(logger.clock().now())
        .message(format_args!("Batch received"))
        .build();
    logger.log(&record);

    let historical = RecordBuilder::new()
        .time(SystemTime::UNIX_EPOCH)
        .message(format_args!("Replayed event"))
        .build();
    logger.log(&historical);

    clock.advance(Duration::from_secs(1));
    logforth::info!(logger, "Import finished");
}
