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

// Key/value encoding conventions follow logfmt (https://brandur.org/logfmt) and its Go reference
// implementation:
// - https://github.com/go-logfmt/logfmt/blob/804e98fff868b206344991c57a8182172e5ba41e/encode.go
// - https://github.com/go-logfmt/logfmt/blob/804e98fff868b206344991c57a8182172e5ba41e/jsonstring.go

use std::fmt;
use std::io::Write;

/// An error returned by [`write_key`] when a key is empty after stripping invalid characters.
#[derive(Debug, Clone, Copy)]
pub struct InvalidKeyError(());

impl fmt::Display for InvalidKeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("logfmt key is empty after stripping invalid characters")
    }
}

impl std::error::Error for InvalidKeyError {}

/// Appends `key` followed by `=` to `buf`, stripping whitespace, control characters, `'='`, and
/// `'"'` from the key.
///
/// # Errors
///
/// Returns an [`InvalidKeyError`] without modifying `buf` if `key` is empty after stripping.
///
/// # Examples
///
/// ```
/// use logforth_logfmt::write_key;
///
/// let mut buf = Vec::new();
/// write_key(&mut buf, "user id").unwrap();
/// assert_eq!(buf, b"userid=");
/// assert!(write_key(&mut buf, " = ").is_err());
/// ```
pub fn write_key(buf: &mut Vec<u8>, key: &str) -> Result<(), InvalidKeyError> {
    if !key.is_empty() && !key.chars().any(is_special) {
        buf.extend_from_slice(key.as_bytes());
        buf.push(b'=');
        return Ok(());
    }

    if key.chars().all(is_special) {
        return Err(InvalidKeyError(()));
    }

    let mut start = 0;
    for (i, c) in key.char_indices() {
        if is_special(c) {
            if start < i {
                buf.extend_from_slice(&key.as_bytes()[start..i]);
            }
            start = i + c.len_utf8();
        }
    }
    if start < key.len() {
        buf.extend_from_slice(&key.as_bytes()[start..]);
    }
    buf.push(b'=');
    Ok(())
}

/// Appends a string value to `buf`.
///
/// Values containing whitespace, control characters, `'='`, or `'"'`, and the literal string
/// `"null"` (to distinguish it from [`write_null`]), are enclosed in double quotes with `\"`, `\\`,
/// `\n`, `\r`, `\t`, and `\u00XX` escapes; other values are appended verbatim.
///
/// # Examples
///
/// ```
/// use logforth_logfmt::write_value;
///
/// let mut buf = Vec::new();
/// write_value(&mut buf, "say \"hi\"");
/// assert_eq!(buf, br#""say \"hi\"""#);
/// ```
pub fn write_value(buf: &mut Vec<u8>, value: &str) {
    if needs_quoting(value) {
        write_quoted_str(buf, value);
    } else {
        buf.extend_from_slice(value.as_bytes());
    }
}

/// Appends the unquoted `null` value to `buf`, representing an absent value.
pub fn write_null(buf: &mut Vec<u8>) {
    buf.extend_from_slice(b"null");
}

/// Appends the [`Display`](fmt::Display) output of `value` to `buf`, quoting and escaping it with
/// the same rules as [`write_value`].
///
/// `value` is formatted once directly into `buf`; a temporary copy is allocated only when the
/// formatted value contains `'"'`, `'\\'`, or control characters that need escaping.
///
/// # Panics
///
/// Panics if the [`Display`](fmt::Display) implementation of `value` returns an error.
///
/// # Examples
///
/// ```
/// use logforth_logfmt::write_display_value;
///
/// let mut buf = Vec::new();
/// write_display_value(&mut buf, format_args!("{}:{}", "main.rs", 42));
/// assert_eq!(buf, b"main.rs:42");
/// ```
pub fn write_display_value(buf: &mut Vec<u8>, value: impl fmt::Display) {
    let start = buf.len();
    write!(buf, "{value}").unwrap();
    // Bytes written through `fmt::Display` are always valid UTF-8.
    let s = std::str::from_utf8(&buf[start..]).unwrap();
    if !needs_quoting(s) {
        return;
    }
    if !s.chars().any(|c| matches!(c, '"' | '\\') || c.is_control()) {
        buf.insert(start, b'"');
        buf.push(b'"');
        return;
    }
    let raw = buf.split_off(start);
    write_quoted_str(buf, std::str::from_utf8(&raw).unwrap());
}

fn is_special(c: char) -> bool {
    c.is_whitespace() || c.is_control() || matches!(c, '=' | '"')
}

fn needs_quoting(s: &str) -> bool {
    s == "null" || s.chars().any(is_special)
}

fn write_quoted_str(buf: &mut Vec<u8>, s: &str) {
    buf.push(b'"');
    let mut start = 0;
    for (i, c) in s.char_indices() {
        let escaped: &[u8] = match c {
            '"' => b"\\\"",
            '\\' => b"\\\\",
            '\n' => b"\\n",
            '\r' => b"\\r",
            '\t' => b"\\t",
            c if c.is_control() => {
                if start < i {
                    buf.extend_from_slice(&s.as_bytes()[start..i]);
                }
                write!(buf, "\\u{:04x}", c as u32).unwrap();
                start = i + c.len_utf8();
                continue;
            }
            _ => continue,
        };
        if start < i {
            buf.extend_from_slice(&s.as_bytes()[start..i]);
        }
        buf.extend_from_slice(escaped);
        start = i + c.len_utf8();
    }
    if start < s.len() {
        buf.extend_from_slice(&s.as_bytes()[start..]);
    }
    buf.push(b'"');
}
