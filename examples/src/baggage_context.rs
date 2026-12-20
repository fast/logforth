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

//! Share request identifiers between synchronous code and a spawned task.
//!
//! Only the request ID is selected for logging. The retry count stays a typed field on the
//! child logger, and the routing hint stays in the request.

use logforth::Logger;
use logforth::append::Stdout;
use logforth::context::baggage::Baggage;
use logforth::context::baggage::BaggageContext;
use logforth::layout::json::JsonLayout;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let logger = logforth::builder()
        .context(BaggageContext::new(&["request_id"]))
        .append(Stdout::new().layout(JsonLayout::new()))
        .build();

    let request = Baggage::from([("request_id", "007"), ("route", "west")]);
    let task = request.scope(|| {
        logforth::info!(logger, "request received");
        let worker = logger.with_fields([("attempt", 2_u64)]);
        tokio::spawn(Baggage::current().scope_async(retry(worker)))
    });
    task.await.unwrap();
    logforth::info!(logger, "worker idle");
}

async fn retry(logger: Logger) {
    tokio::task::yield_now().await;
    logforth::info!(logger, "retrying request");
}
