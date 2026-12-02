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

//! How to log `serde` structs and redact sensitive fields in a custom `Layout`?
//!
//! Borrow `serde::Serialize` values as structured fields with `Value::serde(&attempt)`, then
//! wrap an inner `Layout` with a custom `Layout` that walks record key-values and diagnostics via
//! `ValueView`, replacing sensitive keys across top-level and nested maps or lists before
//! delegating formatting.

use std::collections::BTreeMap;

use logforth::Diagnostic;
use logforth::Error;
use logforth::Layout;
use logforth::append::Stdout;
use logforth::diagnostic::StaticDiagnostic;
use logforth::kv::KeyOwned;
use logforth::kv::KeyValues;
use logforth::kv::KeyView;
use logforth::kv::Value;
use logforth::kv::ValueOwned;
use logforth::kv::ValueView;
use logforth::kv::Visitor;
use logforth::layout::JsonLayout;
use logforth::record::Record;

#[derive(serde::Serialize)]
struct WebhookAttempt<'a> {
    endpoint: &'a str,
    status: u16,
    retry: bool,
    headers: BTreeMap<&'a str, &'a str>,
    credentials: Vec<BTreeMap<&'a str, &'a str>>,
}

#[derive(Debug)]
struct RedactingJsonLayout {
    inner: JsonLayout,
}

impl RedactingJsonLayout {
    fn new() -> Self {
        Self {
            inner: JsonLayout::new().utc(),
        }
    }
}

fn is_sensitive_key(key: &str) -> bool {
    ["authorization", "api_key", "password", "token"]
        .iter()
        .any(|name| key.eq_ignore_ascii_case(name))
}

fn redact_field(key: KeyView, value: ValueView) -> (KeyOwned, ValueOwned) {
    let redacted = if is_sensitive_key(key.as_str()) {
        ValueOwned::from("[REDACTED]")
    } else {
        redact_value(value)
    };
    (key.to_owned(), redacted)
}

fn redact_value(value: ValueView<'_>) -> ValueOwned {
    match value {
        ValueView::Map(map) => ValueOwned::map(map.iter().map(|(k, v)| redact_field(k, v))),
        ValueView::List(list) => ValueOwned::list(list.iter().map(redact_value)),
        ValueView::Serde(v) => redact_value(v.to_owned().view()),
        value => value.to_owned(),
    }
}

#[derive(Debug)]
struct RedactedDiagnostic<'a>(&'a [(KeyOwned, ValueOwned)]);

impl Diagnostic for RedactedDiagnostic<'_> {
    fn visit(&self, visitor: &mut dyn Visitor) -> Result<(), Error> {
        for (key, value) in self.0 {
            visitor.visit(key.view(), value.view())?;
        }
        Ok(())
    }
}

impl Layout for RedactingJsonLayout {
    fn format(
        &self,
        record: &Record,
        diags: &dyn Diagnostic,
        buf: &mut Vec<u8>,
    ) -> Result<(), Error> {
        let redacted_kvs: Vec<_> = record
            .key_values()
            .iter()
            .map(|(k, v)| redact_field(k, v))
            .collect();
        let mut redacted_diags = Vec::new();
        diags.visit(&mut |key: KeyView, value: ValueView| {
            redacted_diags.push(redact_field(key, value));
            Ok(())
        })?;
        let redacted_record = record
            .to_builder()
            .key_values(KeyValues::from(redacted_kvs.as_slice()))
            .build();
        self.inner
            .format(&redacted_record, &RedactedDiagnostic(&redacted_diags), buf)
    }
}

fn main() {
    let logger = logforth::builder()
        .dispatch(|d| {
            d.diagnostic(StaticDiagnostic::new([
                ("tenant", "acme"),
                ("api_key", "tenant-key"),
            ]))
            .append(Stdout::new().with_layout(RedactingJsonLayout::new()))
        })
        .build();
    let attempt = WebhookAttempt {
        endpoint: "/hooks/orders",
        status: 503,
        retry: true,
        headers: BTreeMap::from([
            ("Authorization", "Bearer example"),
            ("API_KEY", "webhook-key"),
        ]),
        credentials: vec![BTreeMap::from([
            ("password", "example-password"),
            ("token", "example-token"),
        ])],
    };
    logforth::info!(
        logger,
        [
            "attempt" = Value::serde(&attempt),
            "password" = "request-password"
        ],
        "Webhook delivery attempted"
    );
    logger.flush();
}
