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

use alloc::borrow::Cow;
use alloc::string::String;
use core::fmt;
use core::iter::FusedIterator;

/// An iterator over the `(key, value)` pairs of a `logfmt` line.
///
/// Pairs are separated by runs of ASCII whitespace or C0 control bytes (`<= 0x20`). To preserve
/// per-line record boundaries across multi-line inputs, split lines first with
/// `input.lines().map(Decoder::new)`. Keys and unescaped values borrow directly from the input
/// slice; quoted values containing backslash escapes allocate an owned string.
///
/// If a syntax error is encountered, [`Decoder`] yields `Some(Err(DecodeError))` once and returns
/// `None` on all subsequent calls.
#[derive(Debug, Clone)]
pub struct Decoder<'a> {
    input: &'a str,
    pos: usize,
}

impl<'a> Decoder<'a> {
    /// Creates a new [`Decoder`] over `input`.
    pub const fn new(input: &'a str) -> Self {
        Self { input, pos: 0 }
    }

    /// Returns the unparsed remainder of the input slice.
    pub fn remainder(&self) -> &'a str {
        &self.input[self.pos..]
    }
}

impl<'a> Iterator for Decoder<'a> {
    type Item = Result<(&'a str, DecodedValue<'a>), DecodeError>;

    fn next(&mut self) -> Option<Self::Item> {
        let input = self.input;
        let bytes = input.as_bytes();
        let mut pos = self.pos;
        let mut fail = |err| {
            self.pos = bytes.len();
            Some(Err(err))
        };

        while pos < bytes.len() && bytes[pos] <= b' ' {
            pos += 1;
        }
        if pos == bytes.len() {
            self.pos = pos;
            return None;
        }

        let key_start = pos;
        while pos < bytes.len() && bytes[pos] > b' ' && !matches!(bytes[pos], b'=' | b'"') {
            pos += 1;
        }
        let key = &input[key_start..pos];
        if let Some(rel) = key.find('\u{fffd}') {
            return fail(DecodeError::new(
                DecodeErrorKind::InvalidKey,
                key_start + rel,
            ));
        }
        if bytes.get(pos) == Some(&b'"') {
            return fail(DecodeError::new(DecodeErrorKind::UnexpectedQuote, pos));
        }
        if bytes.get(pos) != Some(&b'=') {
            self.pos = pos;
            return Some(Ok((key, DecodedValue::Bare)));
        }
        if key.is_empty() {
            return fail(DecodeError::new(DecodeErrorKind::UnexpectedEquals, pos));
        }
        pos += 1;

        let value = if bytes.get(pos) == Some(&b'"') {
            match read_quoted(input, &mut pos) {
                Ok(s) => DecodedValue::Str(s),
                Err(err) => return fail(err),
            }
        } else {
            let val_start = pos;
            while pos < bytes.len() && bytes[pos] > b' ' {
                match bytes[pos] {
                    b'=' => return fail(DecodeError::new(DecodeErrorKind::UnexpectedEquals, pos)),
                    b'"' => return fail(DecodeError::new(DecodeErrorKind::UnexpectedQuote, pos)),
                    _ => pos += 1,
                }
            }
            match &input[val_start..pos] {
                "null" => DecodedValue::Null,
                s => DecodedValue::Str(Cow::Borrowed(s)),
            }
        };
        self.pos = pos;
        Some(Ok((key, value)))
    }
}

impl FusedIterator for Decoder<'_> {}

fn read_quoted<'a>(input: &'a str, pos: &mut usize) -> Result<Cow<'a, str>, DecodeError> {
    *pos += 1;
    let mut start = *pos;
    let mut out: Option<String> = None;
    while let Some(&byte) = input.as_bytes().get(*pos) {
        match byte {
            b'"' => {
                let tail = &input[start..*pos];
                *pos += 1;
                return Ok(match out {
                    Some(mut s) => {
                        s.push_str(tail);
                        Cow::Owned(s)
                    }
                    None => Cow::Borrowed(tail),
                });
            }
            b'\\' => {
                let s = out.get_or_insert_with(String::new);
                s.push_str(&input[start..*pos]);
                s.push(read_escape(input, pos)?);
                start = *pos;
            }
            b if b < b' ' => {
                return Err(DecodeError::new(
                    DecodeErrorKind::UnescapedControlChar,
                    *pos,
                ));
            }
            _ => *pos += 1,
        }
    }
    Err(DecodeError::new(
        DecodeErrorKind::UnterminatedQuote,
        input.len(),
    ))
}

fn read_escape(input: &str, pos: &mut usize) -> Result<char, DecodeError> {
    let esc_idx = *pos;
    let Some(&byte) = input.as_bytes().get(esc_idx + 1) else {
        return Err(DecodeError::new(
            DecodeErrorKind::UnterminatedQuote,
            input.len(),
        ));
    };
    *pos += 2;
    match byte {
        b'"' | b'\\' | b'/' | b'\'' => Ok(char::from(byte)),
        b'b' => Ok('\u{0008}'),
        b'f' => Ok('\u{000c}'),
        b'n' => Ok('\n'),
        b'r' => Ok('\r'),
        b't' => Ok('\t'),
        b'u' => {
            let after_u = &input[*pos..];
            if after_u.len() < 4 && after_u.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(DecodeError::new(
                    DecodeErrorKind::UnterminatedQuote,
                    input.len(),
                ));
            }
            let unit = hex_unit(after_u)
                .ok_or_else(|| DecodeError::new(DecodeErrorKind::InvalidEscape, esc_idx))?;
            *pos += 4;
            if let Some(ch) = char::from_u32(u32::from(unit)) {
                return Ok(ch);
            }
            if unit <= 0xdbff
                && let Some(low) = input[*pos..].strip_prefix("\\u").and_then(hex_unit)
                && (0xdc00..=0xdfff).contains(&low)
            {
                *pos += 6;
                let scalar =
                    0x10000 + ((u32::from(unit) - 0xd800) << 10) + (u32::from(low) - 0xdc00);
                return Ok(char::from_u32(scalar).expect("valid surrogate pair"));
            }
            Ok('\u{fffd}')
        }
        _ => Err(DecodeError::new(DecodeErrorKind::InvalidEscape, esc_idx)),
    }
}

fn hex_unit(input: &str) -> Option<u16> {
    let digits = input.as_bytes().get(..4)?;
    let mut acc = 0u16;
    for &b in digits {
        let nibble = char::from(b).to_digit(16)? as u16;
        acc = (acc << 4) | nibble;
    }
    Some(acc)
}

/// The decoded value of a `logfmt` pair yielded by [`Decoder`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DecodedValue<'a> {
    /// A standalone key with no `=` (such as `retry` in `level=info retry`).
    Bare,
    /// An unquoted `null` token (`key=null`), distinct from the quoted string `key="null"`.
    Null,
    /// A decoded string value from `key=value`, `key="value"`, `key=`, or `key=""`.
    ///
    /// Borrowed from the input slice when no backslash escapes are present, or owned when
    /// unescaped.
    Str(Cow<'a, str>),
}

impl<'a> DecodedValue<'a> {
    /// Returns the flat string view of this value following `go-logfmt` and Grafana Loki
    /// conventions (`""` for [`DecodedValue::Bare`], `"null"` for [`DecodedValue::Null`], and the
    /// unescaped string slice for [`DecodedValue::Str`]).
    pub fn as_str(&self) -> &str {
        match self {
            Self::Bare => "",
            Self::Null => "null",
            Self::Str(s) => s.as_ref(),
        }
    }

    /// Converts this value into a [`Cow<str>`] using the same conventions as
    /// [`DecodedValue::as_str`], preserving zero-copy borrows when possible.
    pub fn into_cow(self) -> Cow<'a, str> {
        match self {
            Self::Bare => Cow::Borrowed(""),
            Self::Null => Cow::Borrowed("null"),
            Self::Str(s) => s,
        }
    }

    /// Returns `true` if this value came from a standalone key with no `=`.
    pub const fn is_bare(&self) -> bool {
        matches!(self, Self::Bare)
    }

    /// Returns `true` if this value came from an unquoted `null` token (`key=null`).
    pub const fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }
}

impl fmt::Display for DecodedValue<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A syntax error returned by [`Decoder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeError {
    kind: DecodeErrorKind,
    offset: usize,
}

impl DecodeError {
    pub(crate) const fn new(kind: DecodeErrorKind, offset: usize) -> Self {
        Self { kind, offset }
    }

    /// Returns the category of this syntax error.
    pub const fn kind(&self) -> DecodeErrorKind {
        self.kind
    }

    /// Returns the zero-based byte offset in the input slice where the error occurred.
    pub const fn offset(&self) -> usize {
        self.offset
    }
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "logfmt syntax error at byte {}: {}",
            self.offset, self.kind
        )
    }
}

impl core::error::Error for DecodeError {}

/// The category of a [`DecodeError`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DecodeErrorKind {
    /// An `'='` appeared without a preceding key or inside an unquoted value.
    UnexpectedEquals,
    /// A `'"'` appeared inside a key or inside an unquoted value.
    UnexpectedQuote,
    /// A key contained `U+FFFD REPLACEMENT CHARACTER`.
    InvalidKey,
    /// A quoted value was not closed before the end of the input.
    UnterminatedQuote,
    /// A quoted value contained an invalid or truncated backslash escape sequence.
    InvalidEscape,
    /// A quoted value contained an unescaped ASCII control character (`< 0x20`).
    UnescapedControlChar,
}

impl fmt::Display for DecodeErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnexpectedEquals => "unexpected '='",
            Self::UnexpectedQuote => "unexpected '\"'",
            Self::InvalidKey => "invalid key",
            Self::UnterminatedQuote => "unterminated quoted value",
            Self::InvalidEscape => "invalid escape sequence",
            Self::UnescapedControlChar => "unescaped control character in quoted value",
        })
    }
}
