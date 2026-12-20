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

//! Write well-formatted journal fields to buffers.

use std::io::Write as _;

use logforth_core::kv::Value;
use logforth_core::kv::ValueView;
use logforth_core::record::Message;

const MAX_FIELD_NAME_LEN: usize = 64;
const ESCAPE_PREFIX: &[u8] = b"ESCAPED_";

pub enum FieldName<'a> {
    WellFormed(&'a str),
    WriteEscaped(&'a str),
}

fn sanitize_key_char(c: char) -> u8 {
    match c {
        'A'..='Z' | '0'..='9' | '_' => c as u8,
        'a'..='z' => c.to_ascii_uppercase() as u8,
        _ => b'_',
    }
}

/// Write an escaped `key` for use in a systemd journal field without intermediate allocations.
///
/// Journal field keys may only contain ASCII uppercase letters `A`..=`Z`, digits `0`..=`9`, and
/// `_`, must start with an ASCII uppercase letter, and are capped at 64 bytes.
fn write_escaped_key(key: &str, buffer: &mut Vec<u8>) {
    let mut chars = key.chars();
    let Some(first_char) = chars.next() else {
        buffer.extend_from_slice(b"EMPTY");
        return;
    };

    let start = buffer.len();
    let first = sanitize_key_char(first_char);
    let mut remaining = MAX_FIELD_NAME_LEN;
    if matches!(first, b'_' | b'0'..=b'9') {
        buffer.extend_from_slice(ESCAPE_PREFIX);
        remaining -= ESCAPE_PREFIX.len();
    }

    buffer.push(first);
    remaining -= 1;

    for c in chars.take(remaining) {
        buffer.push(sanitize_key_char(c));
    }

    // A key such as "code.file" can match a reserved name only after sanitization.
    if matches!(
        &buffer[start..],
        b"PRIORITY"
            | b"MESSAGE"
            | b"SYSLOG_PID"
            | b"SYSLOG_IDENTIFIER"
            | b"CODE_FILE"
            | b"CODE_MODULE"
            | b"CODE_LINE"
    ) {
        buffer.extend_from_slice(ESCAPE_PREFIX);
        buffer[start..].rotate_right(ESCAPE_PREFIX.len());
    }
}

fn put_field_name(buffer: &mut Vec<u8>, name: FieldName<'_>) {
    match name {
        FieldName::WellFormed(name) => buffer.extend_from_slice(name.as_bytes()),
        FieldName::WriteEscaped(name) => write_escaped_key(name, buffer),
    }
}

pub trait PutAsFieldValue {
    fn put_field_value(self, buffer: &mut Vec<u8>);
}

impl PutAsFieldValue for &[u8] {
    fn put_field_value(self, buffer: &mut Vec<u8>) {
        buffer.extend_from_slice(self);
    }
}

impl PutAsFieldValue for Message<'_> {
    fn put_field_value(self, buffer: &mut Vec<u8>) {
        if let Some(s) = self.as_str() {
            buffer.extend_from_slice(s.as_bytes());
        } else {
            write!(buffer, "{self}").unwrap();
        }
    }
}

impl PutAsFieldValue for Value<'_> {
    fn put_field_value(self, buffer: &mut Vec<u8>) {
        match self.view() {
            ValueView::Str(s) => buffer.extend_from_slice(s.as_str().as_bytes()),
            ValueView::Bytes(bytes) => {
                buffer.extend_from_slice(bytes);
            }
            other => {
                write!(buffer, "{other}").unwrap();
            }
        }
    }
}

pub fn put_field_length_encoded<V: PutAsFieldValue>(
    buffer: &mut Vec<u8>,
    name: FieldName<'_>,
    value: V,
) {
    put_field_name(buffer, name);
    buffer.push(b'\n');
    // Reserve the 8-byte little-endian length tag.
    buffer.extend_from_slice(&[0; 8]);
    let value_start = buffer.len();
    value.put_field_value(buffer);
    let value_end = buffer.len();
    let length_bytes = ((value_end - value_start) as u64).to_le_bytes();
    buffer[value_start - 8..value_start].copy_from_slice(&length_bytes);
    buffer.push(b'\n');
}

pub fn put_field_bytes(buffer: &mut Vec<u8>, name: FieldName<'_>, value: &[u8]) {
    if value.contains(&b'\n') {
        put_field_length_encoded(buffer, name, value);
    } else {
        put_field_name(buffer, name);
        buffer.push(b'=');
        buffer.extend_from_slice(value);
        buffer.push(b'\n');
    }
}
