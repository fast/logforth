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

use alloc::vec::Vec;
use core::fmt;
use core::fmt::Write as _;

/// A logfmt encoder that appends space-separated pairs to a byte buffer.
///
/// The first pair of each record is appended without a leading space. An encoding error leaves
/// both the buffer and the separator state unchanged.
#[derive(Debug)]
pub struct Encoder<'a> {
    buf: &'a mut Vec<u8>,
    need_sep: bool,
}

impl<'a> Encoder<'a> {
    /// Creates an encoder at the start of a new record.
    pub const fn new(buf: &'a mut Vec<u8>) -> Self {
        Self {
            buf,
            need_sep: false,
        }
    }

    /// Returns the full contents of the output buffer.
    pub fn buffer(&self) -> &[u8] {
        self.buf
    }

    /// Appends a string field, quoting and escaping the value as required.
    ///
    /// # Errors
    ///
    /// Returns an error if the key is empty after stripping invalid characters.
    pub fn encode_str(&mut self, key: &str, value: &str) -> Result<(), EncodeError> {
        self.write_key(key)?;
        let mut writer = ValueWriter::new(self.buf);
        let _ = writer.write_str(value);
        writer.finish();
        self.need_sep = true;
        Ok(())
    }

    /// Appends a field using the string representation of its value.
    ///
    /// # Errors
    ///
    /// Returns an error if the key is empty after stripping invalid characters or formatting fails.
    pub fn encode(&mut self, key: &str, value: impl fmt::Display) -> Result<(), EncodeError> {
        let entry_start = self.buf.len();
        self.write_key(key)?;
        let mut writer = ValueWriter::new(self.buf);
        if write!(writer, "{value}").is_err() {
            self.buf.truncate(entry_start);
            return Err(EncodeError::new(EncodeErrorKind::Format));
        }
        writer.finish();
        self.need_sep = true;
        Ok(())
    }

    /// Appends a field with an unquoted null value.
    ///
    /// # Errors
    ///
    /// Returns an error if the key is empty after stripping invalid characters.
    pub fn encode_null(&mut self, key: &str) -> Result<(), EncodeError> {
        self.write_key(key)?;
        self.buf.extend_from_slice(b"null");
        self.need_sep = true;
        Ok(())
    }

    /// Appends a newline and starts a new record.
    pub fn end_record(&mut self) {
        self.buf.push(b'\n');
        self.need_sep = false;
    }

    /// Starts a new record without writing a newline.
    pub fn reset(&mut self) {
        self.need_sep = false;
    }

    fn write_key(&mut self, key: &str) -> Result<(), EncodeError> {
        let key = key.trim_start_matches(is_special);
        if key.is_empty() {
            return Err(EncodeError::new(EncodeErrorKind::InvalidKey));
        }
        if self.need_sep {
            self.buf.push(b' ');
        }
        for part in key.split(is_special) {
            self.buf.extend_from_slice(part.as_bytes());
        }
        self.buf.push(b'=');
        Ok(())
    }
}

struct ValueWriter<'a> {
    buf: &'a mut Vec<u8>,
    val_start: usize,
    quoted: bool,
}

impl<'a> ValueWriter<'a> {
    fn new(buf: &'a mut Vec<u8>) -> Self {
        Self {
            val_start: buf.len(),
            buf,
            quoted: false,
        }
    }

    fn finish(self) {
        if self.quoted {
            self.buf.push(b'"');
        } else if &self.buf[self.val_start..] == b"null" {
            self.buf.truncate(self.val_start);
            self.buf.extend_from_slice(b"\"null\"");
        }
    }
}

impl fmt::Write for ValueWriter<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if self.quoted {
            append_escaped_str(self.buf, s);
        } else {
            match s.find(is_special) {
                None => self.buf.extend_from_slice(s.as_bytes()),
                Some(idx) => {
                    self.buf.extend_from_slice(&s.as_bytes()[..idx]);
                    open_quote_in_place(self.buf, self.val_start);
                    self.quoted = true;
                    append_escaped_str(self.buf, &s[idx..]);
                }
            }
        }
        Ok(())
    }
}

fn is_special(c: char) -> bool {
    c.is_whitespace() || c.is_control() || matches!(c, '=' | '"')
}

fn open_quote_in_place(buf: &mut Vec<u8>, val_start: usize) {
    let old_len = buf.len();
    if old_len == val_start {
        buf.push(b'"');
        return;
    }

    // Only ASCII backslashes in the previously unquoted prefix need escaping.
    let backslashes = buf[val_start..old_len]
        .iter()
        .filter(|&&b| b == b'\\')
        .count();
    buf.resize(old_len + 1 + backslashes, 0);
    if backslashes == 0 {
        buf.copy_within(val_start..old_len, val_start + 1);
    } else {
        let mut write = buf.len();
        for read in (val_start..old_len).rev() {
            let b = buf[read];
            write -= 1;
            buf[write] = b;
            if b == b'\\' {
                write -= 1;
                buf[write] = b'\\';
            }
        }
    }
    buf[val_start] = b'"';
}

fn append_escaped_str(buf: &mut Vec<u8>, s: &str) {
    let mut start = 0;
    for (idx, c) in s.char_indices() {
        let mut unicode = *b"\\u0000";
        let escape: &[u8] = match c {
            '"' => b"\\\"",
            '\\' => b"\\\\",
            '\n' => b"\\n",
            '\r' => b"\\r",
            '\t' => b"\\t",
            c if c.is_control() => {
                const HEX: &[u8; 16] = b"0123456789abcdef";
                let code = c as usize;
                unicode[4] = HEX[(code >> 4) & 0xf];
                unicode[5] = HEX[code & 0xf];
                &unicode
            }
            _ => continue,
        };
        buf.extend_from_slice(&s.as_bytes()[start..idx]);
        buf.extend_from_slice(escape);
        start = idx + c.len_utf8();
    }
    buf.extend_from_slice(&s.as_bytes()[start..]);
}

/// An error returned by [`Encoder`] when encoding a key or value fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncodeError {
    kind: EncodeErrorKind,
}

impl EncodeError {
    pub(crate) const fn new(kind: EncodeErrorKind) -> Self {
        Self { kind }
    }

    /// Returns the category of this encoding error.
    pub const fn kind(&self) -> EncodeErrorKind {
        self.kind
    }
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.kind, f)
    }
}

impl core::error::Error for EncodeError {}

/// The category of an [`EncodeError`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum EncodeErrorKind {
    /// The key was empty after stripping invalid characters.
    InvalidKey,
    /// Formatting a [`fmt::Display`] value returned [`fmt::Error`].
    Format,
}

impl fmt::Display for EncodeErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidKey => "logfmt key is empty after stripping invalid characters",
            Self::Format => "failed to format logfmt value",
        })
    }
}
