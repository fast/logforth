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

//! How to capture and assert structured log records in tests?
//!
//! Implement `Append` on an `Arc<Mutex<Vec<...>>>` collector that snapshots each record's level,
//! formatted payload, and structured key-value and diagnostic fields into `ValueOwned` entries.
//! Visiting diagnostics before record key-values preserves call-site override precedence so tests
//! can assert exact levels, messages, and typed field values.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::Mutex;

use logforth::Append;
use logforth::Diagnostic;
use logforth::Error;
use logforth::Logger;
use logforth::diagnostic::StaticDiagnostic;
use logforth::kv::KeyView;
use logforth::kv::ValueOwned;
use logforth::kv::ValueView;
use logforth::record::Level;
use logforth::record::Record;

#[derive(Debug, Clone)]
struct CapturedRecord {
    level: Level,
    message: String,
    fields: BTreeMap<String, ValueOwned>,
}

#[derive(Clone, Debug, Default)]
struct CapturedLogs {
    records: Arc<Mutex<Vec<CapturedRecord>>>,
}

impl CapturedLogs {
    fn records(&self) -> Vec<CapturedRecord> {
        self.records.lock().unwrap().clone()
    }
}

impl Append for CapturedLogs {
    fn append(&self, record: &Record, diags: &dyn Diagnostic) -> Result<(), Error> {
        let mut fields = BTreeMap::new();
        let mut capture = |key: KeyView, value: ValueView| {
            fields.insert(key.as_str().to_owned(), value.to_owned());
            Ok(())
        };
        diags.visit(&mut capture)?;
        record.key_values().visit(&mut capture)?;
        let captured = CapturedRecord {
            level: record.level(),
            message: record.payload().to_string(),
            fields,
        };
        self.records.lock().unwrap().push(captured);
        Ok(())
    }

    fn flush(&self) -> Result<(), Error> {
        Ok(())
    }
}

fn reconcile_invoice(logger: &Logger, invoice_id: &str, amount_cents: i64, retry_count: u64) {
    logforth::info!(
        logger,
        ["invoice_id" = invoice_id, "amount_cents" = amount_cents],
        "Reconciling invoice {invoice_id}"
    );
    if retry_count > 0 {
        logforth::warn!(
            logger,
            [
                "invoice_id" = invoice_id,
                "retry_count" = retry_count,
                "env" = "canary"
            ],
            "Routing retry {retry_count} to canary"
        );
    }
}

fn main() {
    let captured = CapturedLogs::default();
    let logger = logforth::builder()
        .dispatch(|d| {
            d.diagnostic(StaticDiagnostic::new([
                ("service", "billing"),
                ("env", "staging"),
            ]))
            .append(captured.clone())
        })
        .build();
    reconcile_invoice(&logger, "inv-42", 12500, 2);
    logger.flush();

    let records = captured.records();
    assert_eq!(records.len(), 2);
    let started = &records[0];
    assert_eq!(started.level, Level::Info);
    assert_eq!(started.message, "Reconciling invoice inv-42");
    assert_eq!(started.fields["invoice_id"].view().to_str(), Some("inv-42"));
    assert_eq!(started.fields["amount_cents"].view().to_i64(), Some(12500));
    assert_eq!(started.fields["service"].view().to_str(), Some("billing"));
    assert_eq!(started.fields["env"].view().to_str(), Some("staging"));

    let retry = &records[1];
    assert_eq!(retry.level, Level::Warn);
    assert_eq!(retry.message, "Routing retry 2 to canary");
    assert_eq!(retry.fields["retry_count"].view().to_u64(), Some(2));
    assert_eq!(retry.fields["env"].view().to_str(), Some("canary"));
    println!("Verified {} invoice reconciliation records.", records.len());
}
