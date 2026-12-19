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

use std::pin::pin;
use std::task;
use std::task::Waker;

use logforth::append::asynchronous::AsyncBuilder;
use logforth::context::Context;
use logforth::context::TaskLocalContext;
use logforth::context::TaskLocalFutureExt;
use logforth::context::ThreadLocalContext;
use logforth::context::baggage::Baggage;
use logforth::context::baggage::BaggageContext;
use logforth::error::Error;
use logforth::kv::Key;
use logforth::kv::Value;
use logforth::layout::json::JsonLayout;
use serde_json::json;
use tests_integration::RecordingAppender;

#[test]
fn async_appender_captures_selected_strings_alongside_typed_local_fields() {
    let sink = RecordingAppender::with_layout(JsonLayout::new());
    let (appender, guard) = AsyncBuilder::new("baggage")
        .append(sink.clone())
        .build()
        .unwrap();
    let logger = logforth::builder()
        .context(BaggageContext::new(&["request_id", "missing"]))
        .context(ThreadLocalContext::new())
        .context(TaskLocalContext::new())
        .append(appender)
        .build();

    let request = Baggage::from_header("request_id=007;source=edge,trace_id=forged,private=secret");
    {
        let _worker = ThreadLocalContext::scope([("primary", true)]);
        let task = async { logforth::info!(logger, "retry") }
            .with_task_local_context([("attempt", 2_u64)]);
        let mut future = pin!(request.scope_async(task));
        let mut cx = task::Context::from_waker(Waker::noop());
        assert!(future.as_mut().poll(&mut cx).is_ready());
    }
    logforth::info!(logger, "idle");
    guard.flush().unwrap();

    let lines = sink.lines();
    let retry: serde_json::Value = serde_json::from_str(&lines[0]).unwrap();
    assert_eq!(
        retry["context"],
        json!({"request_id": "007", "primary": true, "attempt": 2}),
    );
    let idle: serde_json::Value = serde_json::from_str(&lines[1]).unwrap();
    assert!(idle.get("context").is_none());
}

#[test]
fn selection_follows_requested_order_and_stops_on_visitor_error() {
    let context = BaggageContext::new(&["region", "request_id", "route"]);
    let request = Baggage::from_header("route=internal,request_id=007,region=west");
    let mut seen = Vec::new();
    let result = request.scope(|| {
        context.visit(&mut |key: Key, value: Value| {
            seen.push((key.as_str().to_owned(), value.to_str().unwrap().to_owned()));
            if key.as_str() == "request_id" {
                return Err(Error::new("stop"));
            }
            Ok(())
        })
    });
    assert!(result.is_err());
    assert_eq!(
        seen,
        [
            ("region".to_owned(), "west".to_owned()),
            ("request_id".to_owned(), "007".to_owned())
        ],
    );
}
