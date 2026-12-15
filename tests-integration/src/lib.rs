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

//! Shared integration test utilities for Logforth.

use std::process::Command;
use std::process::Output;
use std::sync::Arc;
use std::sync::Mutex;

use logforth_core::append::Append;
use logforth_core::context::Context;
use logforth_core::error::Error;
use logforth_core::error::ErrorSink;
use logforth_core::kv::KeyView;
use logforth_core::kv::ValueView;
use logforth_core::kv::Visitor;
use logforth_core::layout::Layout;
use logforth_core::layout::PlainTextLayout;
use logforth_core::record::Record;
use logforth_core::record::RecordOwned;

/// Runs the named test in a subprocess and verifies that exactly one test passed.
pub fn run_test_in_subprocess(test_name: &str, configure: impl FnOnce(&mut Command)) -> Output {
    let mut command =
        Command::new(std::env::current_exe().expect("failed to locate current test binary"));
    command.args(["--exact", test_name, "--nocapture"]);
    configure(&mut command);

    let output = command
        .output()
        .expect("failed to spawn child test process");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "{test_name} exited with {}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        output.status
    );
    assert!(
        stdout.lines().any(|line| line == "running 1 test")
            && stdout.contains("test result: ok. 1 passed; 0 failed;"),
        "expected exactly one passing test for {test_name}\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    output
}

/// A captured log event stored by [`RecordingAppender`].
#[derive(Debug, Clone)]
pub struct CapturedEvent {
    /// Owned snapshot of the emitted record.
    pub record: RecordOwned,
    /// `Record::message_static()` observed by the appender before taking the snapshot.
    pub message_static: Option<&'static str>,
    /// Formatted bytes produced by the configured [`Layout`].
    pub formatted: Vec<u8>,
    /// Context entries `(key, value.to_string())` observed during `append`.
    pub context: Vec<(String, String)>,
}

#[derive(Debug)]
struct RecordingState {
    layout: Box<dyn Layout>,
    events: Mutex<Vec<CapturedEvent>>,
}

/// A thread-safe in-memory [`Append`] test double that records events.
#[derive(Debug, Clone)]
pub struct RecordingAppender {
    state: Arc<RecordingState>,
}

impl Default for RecordingAppender {
    fn default() -> Self {
        Self::with_layout(PlainTextLayout::default())
    }
}

impl RecordingAppender {
    /// Creates a new [`RecordingAppender`] using `layout` to format incoming records.
    pub fn with_layout(layout: impl Layout) -> Self {
        Self {
            state: Arc::new(RecordingState {
                layout: Box::new(layout),
                events: Mutex::new(Vec::new()),
            }),
        }
    }

    /// Returns a snapshot of all captured events in arrival order.
    pub fn events(&self) -> Vec<CapturedEvent> {
        self.state.events.lock().unwrap().clone()
    }

    /// Returns rendered messages, using an empty string for absent messages.
    pub fn messages(&self) -> Vec<String> {
        self.state
            .events
            .lock()
            .unwrap()
            .iter()
            .map(|event| {
                event.record.with(|r| {
                    r.message()
                        .map(|message| message.to_string())
                        .unwrap_or_default()
                })
            })
            .collect()
    }

    /// Returns the UTF-8 formatted lines produced by the configured [`Layout`].
    pub fn lines(&self) -> Vec<String> {
        self.state
            .events
            .lock()
            .unwrap()
            .iter()
            .map(|event| {
                std::str::from_utf8(&event.formatted)
                    .expect("formatted output must be valid UTF-8")
                    .to_owned()
            })
            .collect()
    }
}

impl Append for RecordingAppender {
    fn append(&self, record: &Record, ctx: &dyn Context) -> Result<(), Error> {
        let mut formatted = Vec::new();
        self.state.layout.format(record, ctx, &mut formatted)?;
        let context = collect_context(ctx)?;
        let event = CapturedEvent {
            record: record.to_owned(),
            message_static: record.message_static(),
            formatted,
            context,
        };
        self.state.events.lock().unwrap().push(event);
        Ok(())
    }
}

/// An [`Append`] test double that always fails with a fixed message.
#[derive(Debug, Clone, Copy)]
pub struct FailingAppender {
    message: &'static str,
}

impl FailingAppender {
    /// Creates a new [`FailingAppender`] that returns `Error::new(message)` on `append`.
    pub const fn new(message: &'static str) -> Self {
        Self { message }
    }
}

impl Append for FailingAppender {
    fn append(&self, _: &Record, _: &dyn Context) -> Result<(), Error> {
        Err(Error::new(self.message))
    }
}

/// A [`Context`] test double that always fails with a fixed message.
#[derive(Debug, Clone, Copy)]
pub struct FailingContext {
    message: &'static str,
}

impl FailingContext {
    /// Creates a context that returns the given error message when visited.
    pub const fn new(message: &'static str) -> Self {
        Self { message }
    }
}

impl Context for FailingContext {
    fn visit(&self, _: &mut dyn Visitor) -> Result<(), Error> {
        Err(Error::new(self.message))
    }
}

/// A thread-safe [`ErrorSink`] test double that records alternate-formatted error strings.
#[derive(Debug, Clone, Default)]
pub struct RecordingErrorSink {
    errors: Arc<Mutex<Vec<String>>>,
}

impl RecordingErrorSink {
    /// Returns all recorded `{err:#}` error strings in arrival order.
    pub fn errors(&self) -> Vec<String> {
        self.errors.lock().unwrap().clone()
    }
}

impl ErrorSink for RecordingErrorSink {
    fn sink(&self, err: &Error) {
        self.errors.lock().unwrap().push(format!("{err:#}"));
    }
}

/// Collects all entries from `ctx` as `(key, value.to_string())` pairs.
pub fn collect_context(ctx: &dyn Context) -> Result<Vec<(String, String)>, Error> {
    let mut entries = Vec::new();
    ctx.visit(&mut |key: KeyView, value: ValueView| {
        entries.push((key.as_str().to_owned(), value.to_string()));
        Ok(())
    })?;
    Ok(entries)
}

/// Formats a record and its context as UTF-8 text.
pub fn format_record<L: Layout>(layout: &L, record: &Record<'_>, ctx: &dyn Context) -> String {
    let mut buf = Vec::new();
    layout.format(record, ctx, &mut buf).unwrap();
    String::from_utf8(buf).unwrap()
}
