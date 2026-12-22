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

use std::fmt;
use std::io::Write as _;

use logforth_core::kv::Key;
use logforth_core::kv::Value;
use logforth_core::kv::ValueView;
use logforth_core::record::Message;

pub fn metadata(entry: &mut Vec<u8>, name: &'static [u8], value: &[u8]) {
    entry.extend_from_slice(name);
    assignment(entry, value);
}

pub fn extra(entry: &mut Vec<u8>, key: &str, value: &[u8]) {
    custom_name(entry, key);
    assignment(entry, value);
}

pub fn message(entry: &mut Vec<u8>, message: Message<'_>) {
    entry.extend_from_slice(b"MESSAGE");
    match message.as_str() {
        Some(text) => binary(entry, text.as_bytes()),
        None => formatted(entry, message),
    }
}

pub fn attribute(entry: &mut Vec<u8>, key: Key<'_>, value: Value<'_>) {
    custom_name(entry, key.as_str());
    match value.view() {
        ValueView::Bytes(bytes) => binary(entry, bytes),
        ValueView::Str(text) => binary(entry, text.as_str().as_bytes()),
        view => formatted(entry, view),
    }
}

fn custom_name(entry: &mut Vec<u8>, key: &str) {
    const LIMIT: usize = 64;
    const PREFIX: &[u8] = b"ESCAPED_";

    if key.is_empty() {
        entry.extend_from_slice(b"EMPTY");
        return;
    }

    // Each Unicode scalar occupies one byte in the normalized name.
    let mut name = [b'_'; LIMIT];
    let mut len = 0;
    for (slot, ch) in name.iter_mut().zip(key.chars()) {
        if ch.is_ascii_alphanumeric() {
            *slot = ch.to_ascii_uppercase() as u8;
        }
        len += 1;
    }

    let reserved = matches!(
        &name[..len],
        b"PRIORITY"
            | b"MESSAGE"
            | b"SYSLOG_PID"
            | b"SYSLOG_IDENTIFIER"
            | b"CODE_FILE"
            | b"CODE_LINE"
            | b"CODE_MODULE"
    );
    if !name[0].is_ascii_uppercase() || reserved {
        entry.extend_from_slice(PREFIX);
        len = len.min(LIMIT - PREFIX.len());
    }
    entry.extend_from_slice(&name[..len]);
}

fn assignment(entry: &mut Vec<u8>, value: &[u8]) {
    if value.contains(&b'\n') {
        return binary(entry, value);
    }
    entry.push(b'=');
    entry.extend_from_slice(value);
    entry.push(b'\n');
}

fn binary(entry: &mut Vec<u8>, value: &[u8]) {
    entry.push(b'\n');
    entry.extend_from_slice(&(value.len() as u64).to_le_bytes());
    entry.extend_from_slice(value);
    entry.push(b'\n');
}

fn formatted(entry: &mut Vec<u8>, value: impl fmt::Display) {
    // Reserve the length so a deferred formatter only runs once.
    entry.push(b'\n');
    let offset = entry.len();
    entry.extend_from_slice(&0u64.to_le_bytes());
    let start = entry.len();
    write!(entry, "{value}").unwrap();
    let len = (entry.len() - start) as u64;
    entry[offset..start].copy_from_slice(&len.to_le_bytes());
    entry.push(b'\n');
}
