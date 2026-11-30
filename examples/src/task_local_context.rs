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

//! Two requests share a runtime thread while retaining their own log context across a yield.
//! A nested retry overrides the attempt number until the retry finishes.

use logforth::append::Stdout;
use logforth::diagnostic::TaskLocalDiagnostic;
use logforth::diagnostic::task_local::FutureExt;
use logforth::kv::ValueOwned;
use logforth::layout::LogfmtLayout;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let logger = logforth::builder()
        .dispatch(|d| {
            d.diagnostic(TaskLocalDiagnostic::new())
                .append(Stdout::new().with_layout(LogfmtLayout::new().utc()))
        })
        .build();

    let tasks =
        [("req-1", "acme", true), ("req-2", "orbit", false)].map(|(request_id, tenant, retry)| {
            let logger = logger.clone();
            tokio::spawn(
                async move {
                    logforth::info!(logger, "request started");
                    tokio::task::yield_now().await;
                    logforth::info!(logger, "request resumed");
                    if retry {
                        async { logforth::info!(logger, "retrying profile lookup") }
                            .with_task_local_context([("attempt", 2u64)])
                            .await;
                    }
                    logforth::info!(logger, "request finished");
                }
                .with_task_local_context([
                    ("request_id", ValueOwned::from(request_id)),
                    ("tenant", ValueOwned::from(tenant)),
                    ("attempt", ValueOwned::from(1u64)),
                ]),
            )
        });
    for task in tasks {
        task.await.expect("request task failed");
    }
    logger.flush();
}
