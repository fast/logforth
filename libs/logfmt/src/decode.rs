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

// Decoding conventions follow the Go reference implementation:
// - https://github.com/go-logfmt/logfmt/blob/804e98fff868b206344991c57a8182172e5ba41e/decode.go
// - https://github.com/go-logfmt/logfmt/blob/804e98fff868b206344991c57a8182172e5ba41e/jsonstring.go

use std::borrow::Cow;
use std::fmt;

/// An iterator over the key/value pairs of a single logfmt line.
///
/// Pairs are separated by runs of ASCII spaces or control characters (any byte `<= 0x20`). Each
/// pair is one of:
///
/// - `key=value`: an unquoted value, which must not contain `'='` or `'"'`;
/// - `key="quoted value"`: a double-quoted value that may contain spaces, `'='`, and `\"`, `\\`,
///   `\/`, `\'`, `\b`, `\f`, `\n`, `\r`, `\t`, or `\uXXXX` escapes (including UTF-16 surrogate
///   pairs);
/// - `key=` or `key`: a key without a value.
///
/// Keys are borrowed from the input. Values are borrowed unless a quoted value contains escape
/// sequences. Like `go-logfmt`, a missing value (`key`, `key=`, or `key=""`) decodes as an empty
/// string, and `key=null` and `key="null"` both decode as the string `"null"`.
///
/// Input must contain a single record; split multi-line input with [`str::lines`] first.
///
/// # Errors
///
/// Yields a [`SyntaxError`] and then stops on an empty key before `'='`, a `'"'` inside a key or an
/// unquoted value, an `'='` inside an unquoted value, a key containing `U+FFFD`, an unterminated
/// quoted value, or an invalid escape sequence or unescaped control character in a quoted value
/// with escapes.
///
/// # Examples
///
/// ```
/// use logforth_logfmt::Decoder;
///
/// let mut pairs = Decoder::new(r#"level=info msg="say \"hi\"" retry"#);
/// assert_eq!(pairs.next().unwrap().unwrap(), ("level", "info".into()));
/// assert_eq!(pairs.next().unwrap().unwrap(), ("msg", "say \"hi\"".into()));
/// assert_eq!(pairs.next().unwrap().unwrap(), ("retry", "".into()));
/// assert!(pairs.next().is_none());
/// ```
#[derive(Debug, Clone)]
pub struct Decoder<'a> {
    line: &'a str,
    pos: usize,
}

impl<'a> Decoder<'a> {
    /// Creates a new [`Decoder`] over the key/value pairs of `line`.
    pub const fn new(line: &'a str) -> Self {
        Self { line, pos: 0 }
    }

    fn fail(&mut self, kind: SyntaxErrorKind, offset: usize) -> Option<<Self as Iterator>::Item> {
        self.pos = self.line.len();
        Some(Err(SyntaxError { kind, offset }))
    }
}

impl<'a> Iterator for Decoder<'a> {
    type Item = Result<(&'a str, Cow<'a, str>), SyntaxError>;

    fn next(&mut self) -> Option<Self::Item> {
        let line = self.line;
        let bytes = line.as_bytes();

        let start = self.pos + bytes[self.pos..].iter().position(|&c| c > b' ')?;

        let mut pos = start;
        while pos < bytes.len() && bytes[pos] > b' ' && !matches!(bytes[pos], b'=' | b'"') {
            pos += 1;
        }
        // Slicing is safe: `pos` stops at an ASCII byte or the end of `line`.
        let key = &line[start..pos];
        if bytes.get(pos) == Some(&b'"') {
            return self.fail(SyntaxErrorKind::UnexpectedQuote, pos);
        }
        if key.contains('\u{FFFD}') {
            return self.fail(SyntaxErrorKind::InvalidKey, pos);
        }
        if bytes.get(pos) != Some(&b'=') {
            self.pos = pos;
            return Some(Ok((key, Cow::Borrowed(""))));
        }
        if key.is_empty() {
            return self.fail(SyntaxErrorKind::UnexpectedEquals, pos);
        }

        pos += 1;
        match bytes.get(pos) {
            Some(b'"') => {}
            Some(&c) if c > b' ' => {
                let start = pos;
                while pos < bytes.len() && bytes[pos] > b' ' {
                    match bytes[pos] {
                        b'=' => return self.fail(SyntaxErrorKind::UnexpectedEquals, pos),
                        b'"' => return self.fail(SyntaxErrorKind::UnexpectedQuote, pos),
                        _ => pos += 1,
                    }
                }
                self.pos = pos;
                return Some(Ok((key, Cow::Borrowed(&line[start..pos]))));
            }
            _ => {
                self.pos = pos;
                return Some(Ok((key, Cow::Borrowed(""))));
            }
        }

        let open = pos;
        let mut close = None;
        let mut has_escape = false;
        let mut escaped = false;
        for (i, &c) in bytes.iter().enumerate().skip(open + 1) {
            if escaped {
                escaped = false;
            } else if c == b'\\' {
                has_escape = true;
                escaped = true;
            } else if c == b'"' {
                close = Some(i);
                break;
            }
        }
        let Some(close) = close else {
            return self.fail(SyntaxErrorKind::UnterminatedQuotedValue, bytes.len());
        };
        let raw = &line[open + 1..close];
        let value = if has_escape {
            match unquote(raw) {
                Some(value) => Cow::Owned(value),
                None => return self.fail(SyntaxErrorKind::InvalidQuotedValue, close + 1),
            }
        } else {
            Cow::Borrowed(raw)
        };
        self.pos = close + 1;
        Some(Ok((key, value)))
    }
}

/// A syntax error encountered by [`Decoder`].
#[derive(Debug, Clone)]
pub struct SyntaxError {
    kind: SyntaxErrorKind,
    offset: usize,
}

impl SyntaxError {
    /// Returns the category of this error.
    pub fn kind(&self) -> SyntaxErrorKind {
        self.kind
    }

    /// Returns the zero-based byte offset in the decoded line at which this error was detected.
    pub fn offset(&self) -> usize {
        self.offset
    }
}

impl fmt::Display for SyntaxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "logfmt syntax error at byte {}: {}",
            self.offset, self.kind
        )
    }
}

impl std::error::Error for SyntaxError {}

/// The category of a [`SyntaxError`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SyntaxErrorKind {
    /// An `'='` appeared without a preceding key or inside an unquoted value.
    UnexpectedEquals,
    /// A `'"'` appeared inside a key or an unquoted value.
    UnexpectedQuote,
    /// A key contained `U+FFFD REPLACEMENT CHARACTER`.
    InvalidKey,
    /// A quoted value was not closed before the end of the line.
    UnterminatedQuotedValue,
    /// A quoted value contained an invalid escape sequence or an unescaped control character.
    InvalidQuotedValue,
}

impl fmt::Display for SyntaxErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            SyntaxErrorKind::UnexpectedEquals => "unexpected '='",
            SyntaxErrorKind::UnexpectedQuote => "unexpected '\"'",
            SyntaxErrorKind::InvalidKey => "invalid key",
            SyntaxErrorKind::UnterminatedQuotedValue => "unterminated quoted value",
            SyntaxErrorKind::InvalidQuotedValue => "invalid quoted value",
        })
    }
}

// Unescapes the contents of a quoted value containing at least one backslash, returning `None` on
// invalid escapes or unescaped control characters.
fn unquote(s: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c < ' ' {
            return None;
        }
        if c != '\\' {
            out.push(c);
            continue;
        }
        let unescaped = match chars.next()? {
            c @ ('"' | '\\' | '/' | '\'') => c,
            'b' => '\u{8}',
            'f' => '\u{c}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'u' => {
                let rest = chars.as_str();
                let unit = parse_hex4(rest)?;
                chars = rest[4..].chars();
                match char::from_u32(unit) {
                    Some(c) => c,
                    // A high surrogate followed by an escaped low surrogate forms one character;
                    // any other surrogate becomes U+FFFD without consuming the next escape.
                    None => {
                        let rest = chars.as_str();
                        let low = rest.strip_prefix("\\u").and_then(parse_hex4);
                        match low {
                            Some(low @ 0xDC00..=0xDFFF) if unit <= 0xDBFF => {
                                chars = rest[6..].chars();
                                char::from_u32(0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00))?
                            }
                            _ => '\u{FFFD}',
                        }
                    }
                }
            }
            _ => return None,
        };
        out.push(unescaped);
    }
    Some(out)
}

fn parse_hex4(s: &str) -> Option<u32> {
    let digits = s.get(..4)?;
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok()
}
