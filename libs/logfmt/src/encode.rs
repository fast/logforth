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
use alloc::vec::Vec;
use core::fmt;
use core::fmt::Write as _;
use core::num::NonZeroI8;
use core::num::NonZeroI16;
use core::num::NonZeroI32;
use core::num::NonZeroI64;
use core::num::NonZeroI128;
use core::num::NonZeroIsize;
use core::num::NonZeroU8;
use core::num::NonZeroU16;
use core::num::NonZeroU32;
use core::num::NonZeroU64;
use core::num::NonZeroU128;
use core::num::NonZeroUsize;

use crate::DecodedValue;

mod private {
    use alloc::string::String;
    use alloc::vec::Vec;

    #[derive(Clone, Copy)]
    pub struct Token;

    pub trait Sealed {
        fn len(&self, token: Token) -> usize;
        fn truncate(&mut self, token: Token, len: usize);
        fn bytes_from(&self, token: Token, start: usize) -> &[u8];
        fn push_ascii(&mut self, token: Token, byte: u8);
        fn push_str(&mut self, token: Token, s: &str);
        fn quote_prefix(&mut self, token: Token, start: usize, has_backslash: bool);
    }

    impl Sealed for Vec<u8> {
        fn len(&self, _: Token) -> usize {
            Vec::len(self)
        }

        fn truncate(&mut self, _: Token, len: usize) {
            Vec::truncate(self, len);
        }

        fn bytes_from(&self, _: Token, start: usize) -> &[u8] {
            &self[start..]
        }

        fn push_ascii(&mut self, _: Token, byte: u8) {
            debug_assert!(byte.is_ascii());
            self.push(byte);
        }

        fn push_str(&mut self, _: Token, s: &str) {
            self.extend_from_slice(s.as_bytes());
        }

        fn quote_prefix(&mut self, _: Token, start: usize, has_backslash: bool) {
            if !has_backslash {
                self.insert(start, b'"');
                return;
            }

            let old_len = self.len();
            let backslashes = self[start..].iter().filter(|&&b| b == b'\\').count();
            let mut dest = old_len + 1 + backslashes;
            self.resize(dest, 0);
            for src in (start..old_len).rev() {
                let byte = self[src];
                dest -= 1;
                self[dest] = byte;
                if byte == b'\\' {
                    dest -= 1;
                    self[dest] = byte;
                }
            }
            self[start] = b'"';
        }
    }

    impl Sealed for String {
        fn len(&self, _: Token) -> usize {
            String::len(self)
        }

        fn truncate(&mut self, _: Token, len: usize) {
            String::truncate(self, len);
        }

        fn bytes_from(&self, _: Token, start: usize) -> &[u8] {
            &self.as_bytes()[start..]
        }

        fn push_ascii(&mut self, _: Token, byte: u8) {
            debug_assert!(byte.is_ascii());
            self.push(char::from(byte));
        }

        fn push_str(&mut self, _: Token, s: &str) {
            String::push_str(self, s);
        }

        fn quote_prefix(&mut self, _: Token, start: usize, has_backslash: bool) {
            if !has_backslash {
                self.insert(start, '"');
                return;
            }

            let backslashes = self.as_bytes()[start..]
                .iter()
                .filter(|&&b| b == b'\\')
                .count();
            self.reserve(1 + backslashes);
            if backslashes <= 8 {
                let mut end = self.len();
                while let Some(offset) = self[start..end].rfind('\\') {
                    end = start + offset;
                    self.insert(end, '\\');
                }
                self.insert(start, '"');
            } else {
                let tail = self.split_off(start);
                self.push('"');
                for part in tail.split_inclusive('\\') {
                    self.push_str(part);
                    if part.ends_with('\\') {
                        self.push('\\');
                    }
                }
            }
        }
    }
}

/// An output buffer accepted by [`Encoder`].
///
/// This trait is sealed and implemented for [`Vec<u8>`] and [`String`].
pub trait Buffer: private::Sealed {}

impl Buffer for Vec<u8> {}
impl Buffer for String {}

/// A streaming `logfmt` encoder that appends pairs into a caller-supplied [`Buffer`].
///
/// Pairs written to an [`Encoder`] are separated by a single ASCII space (`' '`). Existing buffer
/// contents prior to [`Encoder::new`] are preserved untouched without inserting a leading space
/// before the first pair of a record.
///
/// Encoding operations are atomic on error: if [`Encoder::encode_pair`],
/// [`Encoder::encode_pairs`], [`Encoder::encode_flag`], or [`Encoder::encode_decoded`] returns an
/// [`EncodeError`], the underlying buffer and separator state are restored to their state before
/// the call.
#[derive(Debug)]
pub struct Encoder<'a, B: Buffer = Vec<u8>> {
    buf: &'a mut B,
    need_sep: bool,
}

impl<'a, B: Buffer> Encoder<'a, B> {
    /// Creates a new [`Encoder`] appending to `buf` at the start of a record.
    pub const fn new(buf: &'a mut B) -> Self {
        Self {
            buf,
            need_sep: false,
        }
    }

    /// Returns a shared reference to the underlying buffer.
    pub const fn buffer(&self) -> &B {
        self.buf
    }

    /// Appends a `key=value` pair to the current record.
    ///
    /// Keys strip Unicode whitespace, Unicode control characters, `'='`, `'"'`, and `U+FFFD`.
    /// Values are formatted according to [`Value`] rules, quoting and escaping only when needed.
    ///
    /// # Errors
    ///
    /// Returns an [`EncodeError`] without modifying the buffer if `key` is empty after stripping
    /// invalid characters or if formatting `value` fails.
    pub fn encode_pair<'v>(
        &mut self,
        key: &str,
        value: impl Into<Value<'v>>,
    ) -> Result<(), EncodeError> {
        let entry_start = self.buf.len(private::Token);
        self.write_key(key)?;
        self.buf.push_ascii(private::Token, b'=');
        if write_value(self.buf, value.into()).is_err() {
            self.buf.truncate(private::Token, entry_start);
            return Err(EncodeError::new(EncodeErrorKind::Format));
        }
        self.need_sep = true;
        Ok(())
    }

    /// Appends a sequence of `key=value` pairs to the current record.
    ///
    /// # Errors
    ///
    /// Returns the first [`EncodeError`] encountered, rolling back all pairs written by this call
    /// and restoring the prior separator state.
    pub fn encode_pairs<'v, I, K, V>(&mut self, pairs: I) -> Result<(), EncodeError>
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: Into<Value<'v>>,
    {
        let (start_len, start_sep) = (self.buf.len(private::Token), self.need_sep);
        for (key, value) in pairs {
            if let Err(err) = self.encode_pair(key.as_ref(), value) {
                self.buf.truncate(private::Token, start_len);
                self.need_sep = start_sep;
                return Err(err);
            }
        }
        Ok(())
    }

    /// Appends a standalone valueless `key` flag (without `=`) to the current record.
    ///
    /// # Errors
    ///
    /// Returns an [`EncodeError`] with [`EncodeErrorKind::InvalidKey`] without modifying the
    /// buffer if `key` is empty after stripping invalid characters.
    pub fn encode_flag(&mut self, key: &str) -> Result<(), EncodeError> {
        self.write_key(key)?;
        self.need_sep = true;
        Ok(())
    }

    /// Re-encodes a `(key, value)` pair produced by [`Decoder`][crate::Decoder], applying
    /// [`Encoder`]'s key sanitization and preserving bare flags (`key`), unquoted `null`
    /// (`key=null`), and strings (`key=value` or `key="value"`).
    ///
    /// # Errors
    ///
    /// Returns an [`EncodeError`] with [`EncodeErrorKind::InvalidKey`] without modifying the
    /// buffer if `key` is empty after stripping invalid characters.
    pub fn encode_decoded(
        &mut self,
        key: &str,
        value: &DecodedValue<'_>,
    ) -> Result<(), EncodeError> {
        match value {
            DecodedValue::Bare => self.encode_flag(key),
            DecodedValue::Null => self.encode_pair(key, Value::Null),
            DecodedValue::Str(s) => self.encode_pair(key, s.as_ref()),
        }
    }

    /// Appends a newline (`'\n'`) to the buffer and resets the encoder to the start of a new
    /// record.
    pub fn end_record(&mut self) {
        self.buf.push_ascii(private::Token, b'\n');
        self.need_sep = false;
    }

    /// Resets the encoder to the start of a new record without writing a newline.
    pub fn reset(&mut self) {
        self.need_sep = false;
    }

    fn write_key(&mut self, key: &str) -> Result<(), EncodeError> {
        if !key.is_empty() && !key.chars().any(is_special) {
            if self.need_sep {
                self.buf.push_ascii(private::Token, b' ');
            }
            self.buf.push_str(private::Token, key);
            return Ok(());
        }
        if key.chars().all(is_special) {
            return Err(EncodeError::new(EncodeErrorKind::InvalidKey));
        }
        if self.need_sep {
            self.buf.push_ascii(private::Token, b' ');
        }
        let mut start = 0;
        for (idx, c) in key.match_indices(is_special) {
            self.buf.push_str(private::Token, &key[start..idx]);
            start = idx + c.len();
        }
        self.buf.push_str(private::Token, &key[start..]);
        Ok(())
    }
}

fn is_special(c: char) -> bool {
    c.is_whitespace() || c.is_control() || matches!(c, '=' | '"' | '\u{fffd}')
}

struct RawWriter<'a, B>(&'a mut B);

impl<B: Buffer> fmt::Write for RawWriter<'_, B> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.0.push_str(private::Token, s);
        Ok(())
    }
}

fn write_value(buf: &mut impl Buffer, value: Value<'_>) -> fmt::Result {
    match value {
        Value::Null => buf.push_str(private::Token, "null"),
        Value::Bool(b) => buf.push_str(private::Token, if b { "true" } else { "false" }),
        Value::I64(v) => return write!(RawWriter(buf), "{v}"),
        Value::U64(v) => return write!(RawWriter(buf), "{v}"),
        Value::I128(v) => return write!(RawWriter(buf), "{v}"),
        Value::U128(v) => return write!(RawWriter(buf), "{v}"),
        Value::F32(v) => return write!(RawWriter(buf), "{v}"),
        Value::F64(v) => return write!(RawWriter(buf), "{v}"),
        Value::Char(c) => write_string(buf, c.encode_utf8(&mut [0; 4])),
        Value::Str(s) => write_string(buf, s),
        Value::Arguments(args) => {
            if let Some(s) = args.as_str() {
                write_string(buf, s);
            } else {
                return write_formatted(buf, args);
            }
        }
        Value::Display(d) => return write_formatted(buf, format_args!("{d}")),
        Value::Debug(d) => return write_formatted(buf, format_args!("{d:?}")),
    }
    Ok(())
}

fn write_string(buf: &mut impl Buffer, s: &str) {
    if s == "null" || s.chars().any(is_special) {
        buf.push_ascii(private::Token, b'"');
        write_quoted_body(buf, s);
        buf.push_ascii(private::Token, b'"');
    } else {
        buf.push_str(private::Token, s);
    }
}

fn write_quoted_body(buf: &mut impl Buffer, s: &str) {
    let mut start = 0;
    for (idx, c) in s.char_indices() {
        let mut unicode = *b"\\u0000";
        let escape = match c {
            '"' => "\\\"",
            '\\' => "\\\\",
            '\n' => "\\n",
            '\r' => "\\r",
            '\t' => "\\t",
            '\u{fffd}' => "\\ufffd",
            c if c.is_control() => {
                const HEX: &[u8; 16] = b"0123456789abcdef";
                let code = c as usize;
                unicode[4] = HEX[code >> 4];
                unicode[5] = HEX[code & 15];
                core::str::from_utf8(&unicode).expect("hex digits are ASCII")
            }
            _ => continue,
        };
        buf.push_str(private::Token, &s[start..idx]);
        buf.push_str(private::Token, escape);
        start = idx + c.len_utf8();
    }
    buf.push_str(private::Token, &s[start..]);
}

enum QuoteState {
    Unquoted { has_backslash: bool },
    Quoted,
}

struct FmtAdapter<'a, B> {
    buf: &'a mut B,
    val_start: usize,
    state: QuoteState,
}

impl<B: Buffer> fmt::Write for FmtAdapter<'_, B> {
    fn write_str(&mut self, chunk: &str) -> fmt::Result {
        if let QuoteState::Unquoted { has_backslash } = &mut self.state {
            if !chunk.chars().any(is_special) {
                *has_backslash |= chunk.as_bytes().contains(&b'\\');
                self.buf.push_str(private::Token, chunk);
                return Ok(());
            }
            self.buf
                .quote_prefix(private::Token, self.val_start, *has_backslash);
            self.state = QuoteState::Quoted;
        }
        write_quoted_body(self.buf, chunk);
        Ok(())
    }
}

fn write_formatted(buf: &mut impl Buffer, args: fmt::Arguments<'_>) -> fmt::Result {
    let val_start = buf.len(private::Token);
    let mut adapter = FmtAdapter {
        buf,
        val_start,
        state: QuoteState::Unquoted {
            has_backslash: false,
        },
    };
    adapter.write_fmt(args)?;
    match adapter.state {
        QuoteState::Quoted => buf.push_ascii(private::Token, b'"'),
        QuoteState::Unquoted { .. } => {
            if buf.bytes_from(private::Token, val_start) == b"null" {
                buf.truncate(private::Token, val_start);
                buf.push_str(private::Token, "\"null\"");
            }
        }
    }
    Ok(())
}

/// A borrowed value to encode on the right-hand side of a `logfmt` `key=value` pair.
#[derive(Clone, Copy)]
#[non_exhaustive]
pub enum Value<'a> {
    /// An absent value, encoded as unquoted `null` (distinct from `Value::Str("null")`, which is
    /// encoded as `"null"`).
    Null,
    /// A boolean value (`true` or `false`).
    Bool(bool),
    /// A 64-bit signed integer.
    I64(i64),
    /// A 64-bit unsigned integer.
    U64(u64),
    /// A 128-bit signed integer.
    I128(i128),
    /// A 128-bit unsigned integer.
    U128(u128),
    /// A 32-bit floating-point number.
    F32(f32),
    /// A 64-bit floating-point number.
    F64(f64),
    /// A single Unicode scalar value.
    Char(char),
    /// A string slice, quoted and escaped when needed.
    Str(&'a str),
    /// Pre-constructed [`fmt::Arguments`], formatted in a single pass and quoted/escaped when
    /// needed.
    Arguments(fmt::Arguments<'a>),
    /// A [`fmt::Display`] value, formatted in a single pass and quoted/escaped when needed.
    Display(&'a dyn fmt::Display),
    /// A [`fmt::Debug`] value, formatted in a single pass and quoted/escaped when needed.
    Debug(&'a dyn fmt::Debug),
}

impl<'a> Value<'a> {
    /// Wraps a [`fmt::Display`] reference as a [`Value`].
    pub const fn display(value: &'a dyn fmt::Display) -> Self {
        Self::Display(value)
    }

    /// Wraps a [`fmt::Debug`] reference as a [`Value`].
    pub const fn debug(value: &'a dyn fmt::Debug) -> Self {
        Self::Debug(value)
    }
}

impl fmt::Debug for Value<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Null => f.write_str("Null"),
            Self::Bool(v) => f.debug_tuple("Bool").field(v).finish(),
            Self::I64(v) => f.debug_tuple("I64").field(v).finish(),
            Self::U64(v) => f.debug_tuple("U64").field(v).finish(),
            Self::I128(v) => f.debug_tuple("I128").field(v).finish(),
            Self::U128(v) => f.debug_tuple("U128").field(v).finish(),
            Self::F32(v) => f.debug_tuple("F32").field(v).finish(),
            Self::F64(v) => f.debug_tuple("F64").field(v).finish(),
            Self::Char(v) => f.debug_tuple("Char").field(v).finish(),
            Self::Str(v) => f.debug_tuple("Str").field(v).finish(),
            Self::Arguments(v) => f.debug_tuple("Arguments").field(v).finish(),
            Self::Display(v) => f
                .debug_tuple("Display")
                .field(&format_args!("{v}"))
                .finish(),
            Self::Debug(v) => f.debug_tuple("Debug").field(v).finish(),
        }
    }
}

macro_rules! impl_from_scalar {
    ($ty:ty, |$v:ident| $expr:expr) => {
        impl From<$ty> for Value<'_> {
            fn from($v: $ty) -> Self {
                $expr
            }
        }
    };
}

impl_from_scalar!(bool, |v| Self::Bool(v));
impl_from_scalar!(char, |v| Self::Char(v));
impl_from_scalar!(i8, |v| Self::I64(i64::from(v)));
impl_from_scalar!(i16, |v| Self::I64(i64::from(v)));
impl_from_scalar!(i32, |v| Self::I64(i64::from(v)));
impl_from_scalar!(i64, |v| Self::I64(v));
impl_from_scalar!(i128, |v| Self::I128(v));
impl_from_scalar!(isize, |v| Self::I64(v as i64));
impl_from_scalar!(u8, |v| Self::U64(u64::from(v)));
impl_from_scalar!(u16, |v| Self::U64(u64::from(v)));
impl_from_scalar!(u32, |v| Self::U64(u64::from(v)));
impl_from_scalar!(u64, |v| Self::U64(v));
impl_from_scalar!(u128, |v| Self::U128(v));
impl_from_scalar!(usize, |v| Self::U64(v as u64));
impl_from_scalar!(f32, |v| Self::F32(v));
impl_from_scalar!(f64, |v| Self::F64(v));

impl_from_scalar!(NonZeroI8, |v| Self::I64(i64::from(v.get())));
impl_from_scalar!(NonZeroI16, |v| Self::I64(i64::from(v.get())));
impl_from_scalar!(NonZeroI32, |v| Self::I64(i64::from(v.get())));
impl_from_scalar!(NonZeroI64, |v| Self::I64(v.get()));
impl_from_scalar!(NonZeroI128, |v| Self::I128(v.get()));
impl_from_scalar!(NonZeroIsize, |v| Self::I64(v.get() as i64));
impl_from_scalar!(NonZeroU8, |v| Self::U64(u64::from(v.get())));
impl_from_scalar!(NonZeroU16, |v| Self::U64(u64::from(v.get())));
impl_from_scalar!(NonZeroU32, |v| Self::U64(u64::from(v.get())));
impl_from_scalar!(NonZeroU64, |v| Self::U64(v.get()));
impl_from_scalar!(NonZeroU128, |v| Self::U128(v.get()));
impl_from_scalar!(NonZeroUsize, |v| Self::U64(v.get() as u64));

impl<'a> From<&'a str> for Value<'a> {
    fn from(v: &'a str) -> Self {
        Self::Str(v)
    }
}

impl<'a> From<&'a String> for Value<'a> {
    fn from(v: &'a String) -> Self {
        Self::Str(v.as_str())
    }
}

impl<'a> From<&'a Cow<'_, str>> for Value<'a> {
    fn from(v: &'a Cow<'_, str>) -> Self {
        Self::Str(v.as_ref())
    }
}

impl<'a> From<fmt::Arguments<'a>> for Value<'a> {
    fn from(v: fmt::Arguments<'a>) -> Self {
        Self::Arguments(v)
    }
}

impl<'a, T: Into<Value<'a>>> From<Option<T>> for Value<'a> {
    fn from(v: Option<T>) -> Self {
        match v {
            Some(inner) => inner.into(),
            None => Self::Null,
        }
    }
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
    /// Formatting a [`Value::Arguments`], [`Value::Display`], or [`Value::Debug`] value returned
    /// [`fmt::Error`].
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
