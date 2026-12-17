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

//! Structured key-value pairs for log records and contexts.
//!
//! Native logging macros use [`LogValue`] to borrow structured values. [`Fields`] yields
//! [`Key`] and [`Value`] pairs from both [record attributes][crate::record::Record::attributes]
//! and nested maps. [`Values`] yields the elements of a list. Each view can be passed directly
//! to a logging macro or converted back to a [`Value`] without copying its contents.
//!
//! A [`Value`] can borrow thread-local data and is neither `Send` nor `Sync`. In a `Send` future,
//! await field and message arguments before invoking the macro to avoid holding borrowed fields
//! across `.await`.
//!
//! Owned snapshots ([`KeyOwned`] and [`ValueOwned`]) can cross threads and context scopes.
//! Borrow them with [`KeyOwned::as_key`] and [`ValueOwned::as_value`].
//!
//! Iteration and lookup leave lazy values unevaluated. Use typed accessors on [`Value`] or
//! match on the [`ValueView`] returned by [`Value::view`] to inspect a value. A single
//! [`ValueView::Str`] arm handles all strings. Its [`ValueStr`] retains static borrows.
//! Use [`Value::to_owned`] to snapshot the complete value.
//!
//! [`debug`] and [`display`] wrap owned values or references in [`ValueDebug`] and [`ValueDisplay`]
//! to defer formatting until a field or message argument is rendered.
//! [`lazy`] wraps a closure in a [`ValueLazy`] for fields or message arguments that are expensive
//! to compute.
//!
//! With the `serde` feature enabled, `kv::serde` wraps an owned value or reference in a
//! [`ValueLazy`] that serializes on first access.
//! `ValueOwned::from_serde` and `ValueOwned::try_from_serde` capture snapshots immediately.
//! Borrowed and owned pairs and [`ValueView`] also support `serde::Serialize` with this feature.

use std::borrow::Borrow;
use std::borrow::Cow;
use std::fmt;
use std::fmt::Write as _;
use std::ops::Deref;
use std::rc::Rc;
use std::slice;
use std::sync::Arc;
use std::sync::LazyLock;

use crate::error::Error;
use crate::str::RefStr;

#[cfg(feature = "serde")]
mod value_serde;
#[cfg(feature = "serde")]
pub use self::value_serde::serde;

/// Defers formatting a value or reference through [`fmt::Debug`].
///
/// # Examples
///
/// ```
/// use logforth_core::kv;
///
/// assert_eq!(kv::debug(vec![1, 2]).to_string(), "[1, 2]");
/// ```
pub const fn debug<T: fmt::Debug>(value: T) -> ValueDebug<T> {
    ValueDebug::new(value)
}

/// Defers formatting a value or reference through [`fmt::Display`].
///
/// # Examples
///
/// ```
/// use std::path::Path;
///
/// use logforth_core::kv;
///
/// let err = std::io::Error::other("timeout");
/// assert_eq!(kv::display(&err).to_string(), "timeout");
///
/// let path = Path::new("logforth.log");
/// let field = kv::display(path.display());
/// assert_eq!(field.to_string(), "logforth.log");
/// ```
pub const fn display<T: fmt::Display>(value: T) -> ValueDisplay<T> {
    ValueDisplay::new(value)
}

/// Defers computing a structured field or message argument until its first dereference or display.
///
/// The result is converted into a [`ValueOwned`] snapshot. Dynamic strings must be owned
/// (for example, with `.to_string()`) because the snapshot is `'static`.
///
/// # Examples
///
/// ```
/// use logforth_core::kv;
///
/// let elapsed = kv::lazy(|| 42_u64);
/// assert_eq!(format!("{elapsed} ms"), "42 ms");
/// ```
pub const fn lazy<T, F>(init: F) -> ValueLazy<impl FnOnce() -> ValueOwned>
where
    F: FnOnce() -> T,
    T: Into<ValueOwned>,
{
    ValueLazy::new(move || init().into())
}

/// A visitor that walks structured key-value pairs.
///
/// Implemented automatically for closures of type `FnMut(Key, Value) -> Result<(), Error>`.
pub trait Visitor {
    /// Visits a single key-value pair.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] if processing the entry fails, stopping further traversal.
    fn visit(&mut self, key: Key, value: Value) -> Result<(), Error>;
}

impl<F> Visitor for F
where
    F: FnMut(Key, Value) -> Result<(), Error>,
{
    fn visit(&mut self, key: Key, value: Value) -> Result<(), Error> {
        self(key, value)
    }
}

/// A borrowed key in a structured key-value pair.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Key<'a>(RefStr<'a>);

impl fmt::Display for Key<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for Key<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl Borrow<str> for Key<'_> {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for Key<'_> {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl Key<'static> {
    /// Creates a key from a `'static` string literal, preserving static provenance.
    pub const fn new(k: &'static str) -> Key<'static> {
        Key(RefStr::Static(k))
    }
}

impl<'a> Key<'a> {
    /// Creates a key from a borrowed `&str` with non-`'static` lifetime.
    ///
    /// Prefer [`Key::new`] when the key is a `'static` string literal.
    pub const fn borrowed(k: &'a str) -> Key<'a> {
        Key(RefStr::Borrowed(k))
    }

    /// Returns the underlying key string slice.
    pub const fn as_str(&self) -> &'a str {
        self.0.get()
    }

    /// Returns the key string if it was captured as a static string.
    pub const fn to_static_str(&self) -> Option<&'static str> {
        self.0.get_static()
    }

    /// Borrows a static key string or copies a non-static one.
    pub fn to_cow(&self) -> Cow<'static, str> {
        self.0.into_cow_static()
    }

    /// Converts this borrowed key into an owned [`KeyOwned`], preserving `'static` provenance when
    /// available.
    pub fn to_owned(&self) -> KeyOwned {
        KeyOwned(self.to_cow())
    }
}

/// An owned `'static` key in a structured key-value pair.
#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct KeyOwned(Cow<'static, str>);

macro_rules! impl_key_owned_from {
    ($ty:ty) => {
        impl From<$ty> for KeyOwned {
            fn from(v: $ty) -> Self {
                KeyOwned(Cow::from(v))
            }
        }
    };
}

impl_key_owned_from!(&'static str);
impl_key_owned_from!(String);
impl_key_owned_from!(Cow<'static, str>);

impl From<Box<str>> for KeyOwned {
    fn from(v: Box<str>) -> Self {
        KeyOwned(Cow::Owned(String::from(v)))
    }
}

impl From<Key<'_>> for KeyOwned {
    fn from(k: Key<'_>) -> Self {
        k.to_owned()
    }
}

impl Borrow<str> for KeyOwned {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for KeyOwned {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for KeyOwned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for KeyOwned {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl KeyOwned {
    /// Creates an owned key from a `'static` borrow or owned `String`.
    pub fn new(k: impl Into<Cow<'static, str>>) -> KeyOwned {
        KeyOwned(k.into())
    }

    /// Returns the underlying key string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Borrows this key, preserving static strings.
    pub fn as_key(&self) -> Key<'_> {
        Key(RefStr::from(&self.0))
    }
}

impl From<KeyOwned> for Cow<'static, str> {
    fn from(key: KeyOwned) -> Self {
        key.0
    }
}

impl From<KeyOwned> for String {
    fn from(key: KeyOwned) -> Self {
        key.0.into_owned()
    }
}

/// A string in a [value view][ValueView::Str] that retains a static borrow when available.
///
/// Use [`as_str`][Self::as_str] to read the text or [`to_cow`][Self::to_cow] to keep it
/// beyond the lifetime of the record. Passing the view to a logging macro preserves the
/// original borrow.
///
/// # Examples
///
/// ```
/// use std::borrow::Cow;
///
/// use logforth_core::kv::Value;
/// use logforth_core::kv::ValueView;
///
/// fn label(view: ValueView<'_>) -> Cow<'static, str> {
///     match view {
///         ValueView::Str(s) => s.to_cow(),
///         other => Cow::Owned(other.to_string()),
///     }
/// }
///
/// let method = Value::static_str("GET");
/// assert!(matches!(label(method.view()), Cow::Borrowed("GET")));
/// ```
#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct ValueStr<'a>(RefStr<'a>);

impl<'a> ValueStr<'a> {
    /// Returns the string slice borrowed from the original value.
    pub const fn as_str(&self) -> &'a str {
        self.0.get()
    }

    /// Returns the string if it was captured with a `'static` lifetime.
    pub const fn to_static_str(&self) -> Option<&'static str> {
        self.0.get_static()
    }

    /// Borrows a static string or copies a non-static one.
    pub fn to_cow(&self) -> Cow<'static, str> {
        self.0.into_cow_static()
    }
}

impl AsRef<str> for ValueStr<'_> {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for ValueStr<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self.as_str(), f)
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for ValueStr<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

struct QuotedWriter<'a, 'b>(&'a mut fmt::Formatter<'b>);

impl fmt::Write for QuotedWriter<'_, '_> {
    fn write_str(&mut self, mut rest: &str) -> fmt::Result {
        while let Some(index) = rest
            .bytes()
            .position(|b| !(0x20..=0x7e).contains(&b) || b == b'\\' || b == b'"')
        {
            let (prefix, suffix) = rest.split_at(index);
            self.0.write_str(prefix)?;
            let mut chars = suffix.chars();
            let c = chars.next().unwrap();
            fmt::Display::fmt(&c.escape_debug(), self.0)?;
            rest = chars.as_str();
        }
        self.0.write_str(rest)
    }
}

fn write_quoted_str(f: &mut fmt::Formatter<'_>, s: &str) -> fmt::Result {
    f.write_char('"')?;
    QuotedWriter(f).write_str(s)?;
    f.write_char('"')
}

fn write_container_value(f: &mut fmt::Formatter<'_>, value: Value<'_>) -> fmt::Result {
    match value.view() {
        ValueView::Str(v) => write_quoted_str(f, v.as_str()),
        ValueView::Debug(v) => {
            f.write_char('"')?;
            write!(QuotedWriter(f), "{v}")?;
            f.write_char('"')
        }
        ValueView::Display(v) => {
            f.write_char('"')?;
            write!(QuotedWriter(f), "{v}")?;
            f.write_char('"')
        }
        ValueView::Char(v) => {
            f.write_char('\'')?;
            fmt::Display::fmt(&v.escape_debug(), f)?;
            f.write_char('\'')
        }
        other => fmt::Display::fmt(&other, f),
    }
}

/// A borrowed view of the elements of a [`ValueView::List`].
#[derive(Clone, Copy)]
pub struct Values<'a>(ValuesState<'a>);

#[derive(Clone, Copy)]
enum ValuesState<'a> {
    Borrowed(&'a [Value<'a>]),
    Owned(&'a [ValueOwned]),
}

impl fmt::Debug for Values<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl fmt::Display for Values<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_char('[')?;
        for (index, v) in self.iter().enumerate() {
            if index != 0 {
                f.write_str(", ")?;
            }
            write_container_value(f, v)?;
        }
        f.write_char(']')
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for Values<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter())
    }
}

impl<'a> Values<'a> {
    /// Returns the number of elements.
    pub const fn len(&self) -> usize {
        match self.0 {
            ValuesState::Borrowed(p) => p.len(),
            ValuesState::Owned(p) => p.len(),
        }
    }

    /// Returns `true` if the list is empty.
    pub const fn is_empty(&self) -> bool {
        match self.0 {
            ValuesState::Borrowed(p) => p.is_empty(),
            ValuesState::Owned(p) => p.is_empty(),
        }
    }

    /// Returns an iterator over the list values.
    pub fn iter(&self) -> ValuesIter<'a> {
        match self.0 {
            ValuesState::Borrowed(v) => ValuesIter(ValuesIterState::Borrowed(v.iter())),
            ValuesState::Owned(v) => ValuesIter(ValuesIterState::Owned(v.iter())),
        }
    }
}

impl<'a> IntoIterator for Values<'a> {
    type Item = Value<'a>;
    type IntoIter = ValuesIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a> IntoIterator for &Values<'a> {
    type Item = Value<'a>;
    type IntoIter = ValuesIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// An iterator over list values.
#[derive(Clone)]
pub struct ValuesIter<'a>(ValuesIterState<'a>);

#[derive(Clone)]
enum ValuesIterState<'a> {
    Borrowed(slice::Iter<'a, Value<'a>>),
    Owned(slice::Iter<'a, ValueOwned>),
}

impl fmt::Debug for ValuesIter<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.clone()).finish()
    }
}

impl<'a> Iterator for ValuesIter<'a> {
    type Item = Value<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            ValuesIterState::Borrowed(v) => v.next().copied(),
            ValuesIterState::Owned(v) => v.next().map(ValueOwned::as_value),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match &self.0 {
            ValuesIterState::Borrowed(v) => v.size_hint(),
            ValuesIterState::Owned(v) => v.size_hint(),
        }
    }
}

impl DoubleEndedIterator for ValuesIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            ValuesIterState::Borrowed(v) => v.next_back().copied(),
            ValuesIterState::Owned(v) => v.next_back().map(ValueOwned::as_value),
        }
    }
}

impl ExactSizeIterator for ValuesIter<'_> {}

impl std::iter::FusedIterator for ValuesIter<'_> {}

/// A borrowed value in a key-value pair.
#[derive(Clone, Copy)]
pub struct Value<'a>(ValueState<'a>);

#[derive(Clone, Copy)]
enum ValueState<'a> {
    View(ValueView<'a>),
    Owned(&'a ValueOwned),
    LazyOwned(&'a dyn Deref<Target = ValueOwned>),
}

impl fmt::Debug for Value<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            ValueState::LazyOwned(_) => f
                .debug_tuple("Value")
                .field(&format_args!("<lazy>"))
                .finish(),
            _ => f.debug_tuple("Value").field(&self.view()).finish(),
        }
    }
}

impl fmt::Display for Value<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.view(), f)
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for Value<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.view().serialize(serializer)
    }
}

impl<'a> From<ValueStr<'a>> for Value<'a> {
    fn from(s: ValueStr<'a>) -> Self {
        Self::from_view(ValueView::Str(s))
    }
}

impl<'a> From<Values<'a>> for Value<'a> {
    fn from(values: Values<'a>) -> Self {
        Self::from_view(ValueView::List(values))
    }
}

impl<'a> From<Fields<'a>> for Value<'a> {
    fn from(fields: Fields<'a>) -> Self {
        Self::from_view(ValueView::Map(fields))
    }
}

impl<'a> Value<'a> {
    /// Returns a view of this value, evaluating it if lazy.
    pub fn view(&self) -> ValueView<'a> {
        match self.0 {
            ValueState::View(view) => view,
            ValueState::Owned(o) => o.view_inner(),
            ValueState::LazyOwned(v) => (**v).view_inner(),
        }
    }

    /// Converts this borrowed value into an owned [`ValueOwned`].
    pub fn to_owned(&self) -> ValueOwned {
        let view = match self.0 {
            ValueState::View(view) => view,
            ValueState::Owned(o) => return o.clone(),
            ValueState::LazyOwned(v) => return (**v).clone(),
        };
        match view {
            ValueView::None => ValueOwned::none(),
            ValueView::Str(s) => ValueOwned::str(s.to_cow()),
            ValueView::Bytes(b) => ValueOwned::bytes(b),
            ValueView::Bool(b) => ValueOwned::bool(b),
            ValueView::I64(i) => ValueOwned::i64(i),
            ValueView::U64(u) => ValueOwned::u64(u),
            ValueView::F64(f) => ValueOwned::f64(f),
            ValueView::I128(i) => ValueOwned::i128(i),
            ValueView::U128(u) => ValueOwned::u128(u),
            ValueView::Char(c) => ValueOwned::char(c),
            ValueView::List(l) => ValueOwned::list(l.iter().map(|v| v.to_owned())),
            ValueView::Map(m) => {
                ValueOwned::map(m.iter().map(|(k, v)| (k.to_owned(), v.to_owned())))
            }
            ValueView::Debug(d) => d.into(),
            ValueView::Display(d) => d.into(),
        }
    }

    /// Returns `true` if this value is [`ValueView::None`].
    pub fn is_none(&self) -> bool {
        matches!(self.view(), ValueView::None)
    }

    /// Returns this value as a `bool` if it is [`ValueView::Bool`].
    pub fn to_bool(&self) -> Option<bool> {
        if let ValueView::Bool(b) = self.view() {
            Some(b)
        } else {
            None
        }
    }

    /// Returns this value as an `i64` if it is an integer within `i64::MIN..=i64::MAX`.
    pub fn to_i64(&self) -> Option<i64> {
        match self.view() {
            ValueView::I64(i) => Some(i),
            ValueView::U64(u) if u <= i64::MAX as u64 => Some(u as i64),
            ValueView::I128(i) if i >= i64::MIN as i128 && i <= i64::MAX as i128 => Some(i as i64),
            ValueView::U128(u) if u <= i64::MAX as u128 => Some(u as i64),
            _ => None,
        }
    }

    /// Returns this value as a `u64` if it is a non-negative integer within `0..=u64::MAX`.
    pub fn to_u64(&self) -> Option<u64> {
        match self.view() {
            ValueView::U64(u) => Some(u),
            ValueView::I64(i) if i >= 0 => Some(i as u64),
            ValueView::I128(i) if i >= 0 && i <= u64::MAX as i128 => Some(i as u64),
            ValueView::U128(u) if u <= u64::MAX as u128 => Some(u as u64),
            _ => None,
        }
    }

    /// Returns this value as an `f64` if it is [`ValueView::F64`].
    ///
    /// Integer variants are not coerced to `f64`.
    pub fn to_f64(&self) -> Option<f64> {
        if let ValueView::F64(f) = self.view() {
            Some(f)
        } else {
            None
        }
    }

    /// Returns this value as an `i128` if it is an integer within `i128::MIN..=i128::MAX`.
    pub fn to_i128(&self) -> Option<i128> {
        match self.view() {
            ValueView::I128(i) => Some(i),
            ValueView::I64(i) => Some(i as i128),
            ValueView::U64(u) => Some(u as i128),
            ValueView::U128(u) if u <= i128::MAX as u128 => Some(u as i128),
            _ => None,
        }
    }

    /// Returns this value as a `u128` if it is a non-negative integer within `0..=u128::MAX`.
    pub fn to_u128(&self) -> Option<u128> {
        match self.view() {
            ValueView::U128(u) => Some(u),
            ValueView::U64(u) => Some(u as u128),
            ValueView::I64(i) if i >= 0 => Some(i as u128),
            ValueView::I128(i) if i >= 0 => Some(i as u128),
            _ => None,
        }
    }

    /// Returns this value as a `char` if it is [`ValueView::Char`].
    pub fn to_char(&self) -> Option<char> {
        if let ValueView::Char(c) = self.view() {
            Some(c)
        } else {
            None
        }
    }

    /// Returns the string slice if this value is a [`ValueView::Str`].
    pub fn to_str(&self) -> Option<&'a str> {
        Some(self.string()?.as_str())
    }

    /// Returns the string if this value retains a `'static` borrow.
    pub fn to_static_str(&self) -> Option<&'static str> {
        self.string()?.to_static_str()
    }

    /// Returns a string value as a [`Cow`], borrowing static strings and copying other strings.
    pub fn to_cow(&self) -> Option<Cow<'static, str>> {
        Some(self.string()?.to_cow())
    }

    /// Returns this value as a byte slice if it is [`ValueView::Bytes`].
    pub fn to_bytes(&self) -> Option<&'a [u8]> {
        if let ValueView::Bytes(b) = self.view() {
            Some(b)
        } else {
            None
        }
    }

    /// Returns this value as a [`ValueDisplay`] if it is [`ValueView::Display`].
    pub fn to_display(&self) -> Option<ValueDisplay<&'a dyn fmt::Display>> {
        if let ValueView::Display(d) = self.view() {
            Some(d)
        } else {
            None
        }
    }

    /// Returns the elements of a [`ValueView::List`].
    pub fn to_list(&self) -> Option<Values<'a>> {
        if let ValueView::List(l) = self.view() {
            Some(l)
        } else {
            None
        }
    }

    /// Returns the fields of a [`ValueView::Map`].
    pub fn to_map(&self) -> Option<Fields<'a>> {
        if let ValueView::Map(m) = self.view() {
            Some(m)
        } else {
            None
        }
    }

    /// Returns this value as a [`ValueDebug`] if it is [`ValueView::Debug`].
    pub fn to_debug(&self) -> Option<ValueDebug<&'a dyn fmt::Debug>> {
        if let ValueView::Debug(d) = self.view() {
            Some(d)
        } else {
            None
        }
    }

    /// Creates a value representing the absence of data.
    pub const fn none() -> Value<'a> {
        Self::from_view(ValueView::None)
    }

    /// Creates a value from a borrowed string.
    pub const fn str(s: &'a str) -> Self {
        Self::from_view(ValueView::Str(ValueStr(RefStr::Borrowed(s))))
    }

    /// Creates a value from a static string.
    pub const fn static_str(s: &'static str) -> Self {
        Self::from_view(ValueView::Str(ValueStr(RefStr::Static(s))))
    }

    /// Creates a value from a byte slice.
    pub const fn bytes(b: &'a [u8]) -> Self {
        Self::from_view(ValueView::Bytes(b))
    }

    /// Creates a value from a boolean.
    pub const fn bool(b: bool) -> Self {
        Self::from_view(ValueView::Bool(b))
    }

    /// Creates a value from a signed 64-bit integer.
    pub const fn i64(i: i64) -> Self {
        Self::from_view(ValueView::I64(i))
    }

    /// Creates a value from an unsigned 64-bit integer.
    pub const fn u64(u: u64) -> Self {
        Self::from_view(ValueView::U64(u))
    }

    /// Creates a value from a 64-bit floating point number.
    pub const fn f64(f: f64) -> Self {
        Self::from_view(ValueView::F64(f))
    }

    /// Creates a value from a signed 128-bit integer.
    pub const fn i128(i: i128) -> Self {
        Self::from_view(ValueView::I128(i))
    }

    /// Creates a value from an unsigned 128-bit integer.
    pub const fn u128(u: u128) -> Self {
        Self::from_view(ValueView::U128(u))
    }

    /// Creates a value from a Unicode scalar value.
    pub const fn char(c: char) -> Self {
        Self::from_view(ValueView::Char(c))
    }

    /// Creates a value from a borrowed list of values.
    pub const fn list(values: &'a [Value<'a>]) -> Self {
        Self::from_view(ValueView::List(Values(ValuesState::Borrowed(values))))
    }

    /// Creates a value from a borrowed map of key-value pairs.
    pub const fn map(fields: &'a [(Key<'a>, Value<'a>)]) -> Self {
        Self::from_view(ValueView::Map(Fields(FieldsState::Borrowed(fields))))
    }

    /// Creates a value that is formatted lazily with [`fmt::Debug`].
    pub const fn debug(d: &'a dyn fmt::Debug) -> Self {
        Self::from_view(ValueView::Debug(ValueDebug::new(d)))
    }

    /// Creates a value that is formatted lazily with [`fmt::Display`].
    pub const fn display(d: &'a dyn fmt::Display) -> Self {
        Self::from_view(ValueView::Display(ValueDisplay::new(d)))
    }

    /// Creates a value borrowing an owned [`ValueOwned`].
    pub const fn owned(v: &'a ValueOwned) -> Self {
        Value(ValueState::Owned(v))
    }

    /// Creates a value borrowing a lazily initialized [`ValueOwned`].
    ///
    /// Inspection dereferences the source, which can be a [`ValueLazy`], a [`std::cell::LazyCell`],
    /// or any other type implementing `Deref<Target = ValueOwned>`.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::LazyLock;
    ///
    /// use logforth_core::kv::Value;
    /// use logforth_core::kv::ValueOwned;
    ///
    /// let lazy = LazyLock::new(|| ValueOwned::from("computed"));
    /// let value = Value::lazy_owned(&lazy);
    /// assert_eq!(value.to_str(), Some("computed"));
    /// ```
    pub const fn lazy_owned(v: &'a dyn Deref<Target = ValueOwned>) -> Self {
        Value(ValueState::LazyOwned(v))
    }

    const fn from_view(view: ValueView<'a>) -> Self {
        Value(ValueState::View(view))
    }

    fn string(&self) -> Option<ValueStr<'a>> {
        match self.view() {
            ValueView::Str(s) => Some(s),
            _ => None,
        }
    }
}

/// A value that can be captured as a borrowed structured [`Value`] for logging.
///
/// Native logging macros use this trait to borrow the value in a field such as `["key" = value]`.
/// [`debug`] and [`display`] defer formatting through [`ValueDebug`] and [`ValueDisplay`].
/// [`lazy`] defers computation until first access. With the `serde` feature enabled,
/// `kv::serde` defers serialization of an owned value or reference.
///
/// Custom implementations can expose a scalar with [`Value::str`] or [`Value::u64`], borrow a
/// snapshot with [`Value::owned`] or [`Value::lazy_owned`], or defer formatting with
/// [`Value::debug`] or [`Value::display`].
///
/// String literals in native macros preserve their `'static` lifetime. The [`LogValue`]
/// implementations for `str` and `String` borrow the string from `self`. Pass a named static
/// string through [`Value::static_str`] to retain its lifetime across owned snapshots.
pub trait LogValue {
    /// Projects `self` as a borrowed [`Value`].
    fn log_value(&self) -> Value<'_>;
}

impl<T: LogValue + ?Sized> LogValue for &T {
    fn log_value(&self) -> Value<'_> {
        (**self).log_value()
    }
}

impl<T: LogValue + ?Sized> LogValue for &mut T {
    fn log_value(&self) -> Value<'_> {
        (**self).log_value()
    }
}

impl<T: LogValue + ?Sized> LogValue for Box<T> {
    fn log_value(&self) -> Value<'_> {
        (**self).log_value()
    }
}

impl<T: LogValue + ?Sized> LogValue for Rc<T> {
    fn log_value(&self) -> Value<'_> {
        (**self).log_value()
    }
}

impl<T: LogValue + ?Sized> LogValue for Arc<T> {
    fn log_value(&self) -> Value<'_> {
        (**self).log_value()
    }
}

impl<B: ToOwned + LogValue + ?Sized> LogValue for Cow<'_, B> {
    fn log_value(&self) -> Value<'_> {
        (**self).log_value()
    }
}

impl<T: LogValue> LogValue for Option<T> {
    fn log_value(&self) -> Value<'_> {
        match self {
            Some(v) => v.log_value(),
            None => Value::none(),
        }
    }
}

macro_rules! impl_scalar_log_value {
    ($ty:ty, |$v:ident| $expr:expr) => {
        impl LogValue for $ty {
            fn log_value(&self) -> Value<'_> {
                let $v = *self;
                $expr
            }
        }
    };
}

impl_scalar_log_value!(bool, |v| Value::bool(v));
impl_scalar_log_value!(char, |v| Value::char(v));
impl_scalar_log_value!(i8, |v| Value::i64(i64::from(v)));
impl_scalar_log_value!(i16, |v| Value::i64(i64::from(v)));
impl_scalar_log_value!(i32, |v| Value::i64(i64::from(v)));
impl_scalar_log_value!(i64, |v| Value::i64(v));
impl_scalar_log_value!(i128, |v| Value::i128(v));
impl_scalar_log_value!(isize, |v| Value::i64(v as i64));
impl_scalar_log_value!(u8, |v| Value::u64(u64::from(v)));
impl_scalar_log_value!(u16, |v| Value::u64(u64::from(v)));
impl_scalar_log_value!(u32, |v| Value::u64(u64::from(v)));
impl_scalar_log_value!(u64, |v| Value::u64(v));
impl_scalar_log_value!(u128, |v| Value::u128(v));
impl_scalar_log_value!(usize, |v| Value::u64(v as u64));
impl_scalar_log_value!(f32, |v| Value::f64(f64::from(v)));
impl_scalar_log_value!(f64, |v| Value::f64(v));

impl_scalar_log_value!(std::num::NonZeroI8, |v| Value::i64(i64::from(v.get())));
impl_scalar_log_value!(std::num::NonZeroI16, |v| Value::i64(i64::from(v.get())));
impl_scalar_log_value!(std::num::NonZeroI32, |v| Value::i64(i64::from(v.get())));
impl_scalar_log_value!(std::num::NonZeroI64, |v| Value::i64(v.get()));
impl_scalar_log_value!(std::num::NonZeroI128, |v| Value::i128(v.get()));
impl_scalar_log_value!(std::num::NonZeroIsize, |v| Value::i64(v.get() as i64));
impl_scalar_log_value!(std::num::NonZeroU8, |v| Value::u64(u64::from(v.get())));
impl_scalar_log_value!(std::num::NonZeroU16, |v| Value::u64(u64::from(v.get())));
impl_scalar_log_value!(std::num::NonZeroU32, |v| Value::u64(u64::from(v.get())));
impl_scalar_log_value!(std::num::NonZeroU64, |v| Value::u64(v.get()));
impl_scalar_log_value!(std::num::NonZeroU128, |v| Value::u128(v.get()));
impl_scalar_log_value!(std::num::NonZeroUsize, |v| Value::u64(v.get() as u64));

impl LogValue for str {
    fn log_value(&self) -> Value<'_> {
        Value::str(self)
    }
}

impl LogValue for String {
    fn log_value(&self) -> Value<'_> {
        Value::str(self.as_str())
    }
}

impl LogValue for [u8] {
    fn log_value(&self) -> Value<'_> {
        Value::bytes(self)
    }
}

impl<T, const N: usize> LogValue for [T; N]
where
    [T]: LogValue,
{
    fn log_value(&self) -> Value<'_> {
        self.as_slice().log_value()
    }
}

impl<T> LogValue for Vec<T>
where
    [T]: LogValue,
{
    fn log_value(&self) -> Value<'_> {
        self.as_slice().log_value()
    }
}

impl LogValue for Value<'_> {
    fn log_value(&self) -> Value<'_> {
        *self
    }
}

impl LogValue for ValueOwned {
    fn log_value(&self) -> Value<'_> {
        Value::owned(self)
    }
}

impl LogValue for ValueStr<'_> {
    fn log_value(&self) -> Value<'_> {
        Value::from(*self)
    }
}

impl LogValue for Values<'_> {
    fn log_value(&self) -> Value<'_> {
        Value::from(*self)
    }
}

impl LogValue for Fields<'_> {
    fn log_value(&self) -> Value<'_> {
        Value::from(*self)
    }
}

impl LogValue for [Value<'_>] {
    fn log_value(&self) -> Value<'_> {
        Value::list(self)
    }
}

impl LogValue for [ValueOwned] {
    fn log_value(&self) -> Value<'_> {
        Value::from(Values(ValuesState::Owned(self)))
    }
}

impl LogValue for [(Key<'_>, Value<'_>)] {
    fn log_value(&self) -> Value<'_> {
        Value::map(self)
    }
}

impl LogValue for [(KeyOwned, ValueOwned)] {
    fn log_value(&self) -> Value<'_> {
        Value::from(Fields::from(self))
    }
}

/// An owned value in a key-value pair.
#[derive(Clone)]
pub struct ValueOwned(ValueOwnedState);

impl fmt::Debug for ValueOwned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ValueOwned")
            .field(&self.view_inner())
            .finish()
    }
}

impl fmt::Display for ValueOwned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.view_inner(), f)
    }
}

#[derive(Clone)]
enum ValueOwnedState {
    None,
    Bool(bool),
    I64(i64),
    U64(u64),
    F64(f64),
    I128(i128),
    U128(u128),
    Char(char),
    Str(Cow<'static, str>),
    Bytes(Box<[u8]>),
    List(Box<[ValueOwned]>),
    Map(Box<[(KeyOwned, ValueOwned)]>),
}

macro_rules! impl_value_owned_from {
    ($ty:ty, |$v:ident| $expr:expr) => {
        impl From<$ty> for ValueOwned {
            fn from($v: $ty) -> Self {
                $expr
            }
        }
    };
}

impl_value_owned_from!(bool, |v| Self::bool(v));
impl_value_owned_from!(char, |v| Self::char(v));
impl_value_owned_from!(i8, |v| Self::i64(i64::from(v)));
impl_value_owned_from!(i16, |v| Self::i64(i64::from(v)));
impl_value_owned_from!(i32, |v| Self::i64(i64::from(v)));
impl_value_owned_from!(i64, |v| Self::i64(v));
impl_value_owned_from!(i128, |v| Self::i128(v));
impl_value_owned_from!(isize, |v| Self::i64(v as i64));
impl_value_owned_from!(u8, |v| Self::u64(u64::from(v)));
impl_value_owned_from!(u16, |v| Self::u64(u64::from(v)));
impl_value_owned_from!(u32, |v| Self::u64(u64::from(v)));
impl_value_owned_from!(u64, |v| Self::u64(v));
impl_value_owned_from!(u128, |v| Self::u128(v));
impl_value_owned_from!(usize, |v| Self::u64(v as u64));
impl_value_owned_from!(f32, |v| Self::f64(f64::from(v)));
impl_value_owned_from!(f64, |v| Self::f64(v));
impl_value_owned_from!(std::num::NonZeroI8, |v| Self::i64(i64::from(v.get())));
impl_value_owned_from!(std::num::NonZeroI16, |v| Self::i64(i64::from(v.get())));
impl_value_owned_from!(std::num::NonZeroI32, |v| Self::i64(i64::from(v.get())));
impl_value_owned_from!(std::num::NonZeroI64, |v| Self::i64(v.get()));
impl_value_owned_from!(std::num::NonZeroI128, |v| Self::i128(v.get()));
impl_value_owned_from!(std::num::NonZeroIsize, |v| Self::i64(v.get() as i64));
impl_value_owned_from!(std::num::NonZeroU8, |v| Self::u64(u64::from(v.get())));
impl_value_owned_from!(std::num::NonZeroU16, |v| Self::u64(u64::from(v.get())));
impl_value_owned_from!(std::num::NonZeroU32, |v| Self::u64(u64::from(v.get())));
impl_value_owned_from!(std::num::NonZeroU64, |v| Self::u64(v.get()));
impl_value_owned_from!(std::num::NonZeroU128, |v| Self::u128(v.get()));
impl_value_owned_from!(std::num::NonZeroUsize, |v| Self::u64(v.get() as u64));
impl_value_owned_from!(String, |v| Self::str(v));
impl_value_owned_from!(&'static str, |v| Self::str(v));
impl_value_owned_from!(Cow<'static, str>, |v| Self::str(v));
impl_value_owned_from!(Box<str>, |v| Self::str(String::from(v)));
impl_value_owned_from!(Vec<u8>, |v| Self::bytes(v));
impl_value_owned_from!(Box<[u8]>, |v| Self::bytes(v));

impl From<Value<'_>> for ValueOwned {
    fn from(v: Value<'_>) -> Self {
        v.to_owned()
    }
}

impl<T: Into<ValueOwned>> From<Option<T>> for ValueOwned {
    fn from(v: Option<T>) -> Self {
        match v {
            Some(v) => v.into(),
            None => Self::none(),
        }
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for ValueOwned {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.view_inner().serialize(serializer)
    }
}

impl ValueOwned {
    /// Borrows this snapshot as a [`Value`].
    pub const fn as_value(&self) -> Value<'_> {
        Value::owned(self)
    }

    fn view_inner(&self) -> ValueView<'_> {
        match &self.0 {
            ValueOwnedState::None => ValueView::None,
            ValueOwnedState::Bool(b) => ValueView::Bool(*b),
            ValueOwnedState::I64(i) => ValueView::I64(*i),
            ValueOwnedState::U64(u) => ValueView::U64(*u),
            ValueOwnedState::F64(f) => ValueView::F64(*f),
            ValueOwnedState::I128(i) => ValueView::I128(*i),
            ValueOwnedState::U128(u) => ValueView::U128(*u),
            ValueOwnedState::Char(c) => ValueView::Char(*c),
            ValueOwnedState::Str(s) => ValueView::Str(ValueStr(RefStr::from(s))),
            ValueOwnedState::Bytes(b) => ValueView::Bytes(b),
            ValueOwnedState::List(l) => ValueView::List(Values(ValuesState::Owned(l))),
            ValueOwnedState::Map(m) => ValueView::Map(Fields::from(m.as_ref())),
        }
    }

    /// Creates an owned value representing the absence of data.
    pub const fn none() -> ValueOwned {
        ValueOwned(ValueOwnedState::None)
    }

    /// Creates an owned value from a boolean.
    pub const fn bool(b: bool) -> ValueOwned {
        ValueOwned(ValueOwnedState::Bool(b))
    }

    /// Creates an owned value from a signed 64-bit integer.
    pub const fn i64(i: i64) -> ValueOwned {
        ValueOwned(ValueOwnedState::I64(i))
    }

    /// Creates an owned value from an unsigned 64-bit integer.
    pub const fn u64(u: u64) -> ValueOwned {
        ValueOwned(ValueOwnedState::U64(u))
    }

    /// Creates an owned value from a 64-bit floating point number.
    pub const fn f64(f: f64) -> ValueOwned {
        ValueOwned(ValueOwnedState::F64(f))
    }

    /// Creates an owned value from a signed 128-bit integer.
    pub const fn i128(i: i128) -> ValueOwned {
        ValueOwned(ValueOwnedState::I128(i))
    }

    /// Creates an owned value from an unsigned 128-bit integer.
    pub const fn u128(u: u128) -> ValueOwned {
        ValueOwned(ValueOwnedState::U128(u))
    }

    /// Creates an owned value from a Unicode scalar value.
    pub const fn char(c: char) -> ValueOwned {
        ValueOwned(ValueOwnedState::Char(c))
    }

    /// Creates an owned value from a string.
    pub fn str(s: impl Into<Cow<'static, str>>) -> ValueOwned {
        ValueOwned(ValueOwnedState::Str(s.into()))
    }

    /// Creates an owned value from bytes.
    pub fn bytes(b: impl Into<Box<[u8]>>) -> ValueOwned {
        ValueOwned(ValueOwnedState::Bytes(b.into()))
    }

    /// Creates an owned value from a list of owned values.
    pub fn list(l: impl IntoIterator<Item = ValueOwned>) -> ValueOwned {
        ValueOwned(ValueOwnedState::List(l.into_iter().collect()))
    }

    /// Creates an owned value from an insertion-ordered sequence of owned key-value pairs.
    pub fn map(m: impl IntoIterator<Item = (KeyOwned, ValueOwned)>) -> ValueOwned {
        ValueOwned(ValueOwnedState::Map(m.into_iter().collect()))
    }
}

/// A value that uses [`fmt::Debug`] for both formatting traits and structured logging.
///
/// Conversion to [`ValueOwned`] stores the formatted text as a string. With the `serde` feature,
/// `serde::Serialize` serializes the same string.
#[derive(Clone, Copy)]
pub struct ValueDebug<T>(T);

impl<T> ValueDebug<T> {
    /// Wraps a value or reference for deferred [`fmt::Debug`] formatting.
    pub const fn new(value: T) -> Self {
        Self(value)
    }
}

impl<T: fmt::Debug> fmt::Debug for ValueDebug<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

impl<T: fmt::Debug> fmt::Display for ValueDebug<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

impl<T: fmt::Debug> LogValue for ValueDebug<T> {
    fn log_value(&self) -> Value<'_> {
        Value::debug(&self.0)
    }
}

impl<T: fmt::Debug> From<ValueDebug<T>> for ValueOwned {
    fn from(value: ValueDebug<T>) -> Self {
        ValueOwned::str(format!("{value}"))
    }
}

#[cfg(feature = "serde")]
impl<T: fmt::Debug> serde::Serialize for ValueDebug<T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

/// A value that uses [`fmt::Display`] for both formatting traits and structured logging.
///
/// Conversion to [`ValueOwned`] stores the formatted text as a string. With the `serde` feature,
/// `serde::Serialize` serializes the same string.
#[derive(Clone, Copy)]
pub struct ValueDisplay<T>(T);

impl<T> ValueDisplay<T> {
    /// Wraps a value or reference for deferred [`fmt::Display`] formatting.
    pub const fn new(value: T) -> Self {
        Self(value)
    }
}

impl<T: fmt::Display> fmt::Debug for ValueDisplay<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl<T: fmt::Display> fmt::Display for ValueDisplay<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl<T: fmt::Display> LogValue for ValueDisplay<T> {
    fn log_value(&self) -> Value<'_> {
        Value::display(&self.0)
    }
}

impl<T: fmt::Display> From<ValueDisplay<T>> for ValueOwned {
    fn from(value: ValueDisplay<T>) -> Self {
        ValueOwned::str(value.to_string())
    }
}

#[cfg(feature = "serde")]
impl<T: fmt::Display> serde::Serialize for ValueDisplay<T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

/// A log value whose snapshot is shared across appenders.
///
/// Dereferencing, displaying, or serializing via `serde::Serialize` (with the `serde` feature)
/// initializes the snapshot on first access and reuses it thereafter. Display formats the snapshot
/// through its [`Value`]. Debug formatting does not invoke the initializer.
///
/// Appenders that eagerly snapshot accepted records on the calling thread, such as async appenders
/// using [`Record::to_owned`][crate::record::Record::to_owned], evaluate the value on that thread.
/// Dereferencing, displaying, or serializing the same instance from its own initializer may
/// deadlock or panic.
///
/// # Panics
///
/// If the initializer panics, the instance is poisoned and subsequent accesses to its snapshot
/// panic.
pub struct ValueLazy<F = fn() -> ValueOwned>(LazyLock<ValueOwned, F>);

impl<F: FnOnce() -> ValueOwned> ValueLazy<F> {
    /// Creates a value that runs `init` when its snapshot is first accessed.
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_core::kv::ValueLazy;
    /// use logforth_core::kv::ValueOwned;
    ///
    /// static ATTEMPTS: ValueLazy = ValueLazy::new(|| ValueOwned::from(3_u64));
    /// assert_eq!(ATTEMPTS.as_value().to_u64(), Some(3));
    /// ```
    pub const fn new(init: F) -> Self {
        Self(LazyLock::new(init))
    }
}

impl<F: FnOnce() -> ValueOwned> Deref for ValueLazy<F> {
    type Target = ValueOwned;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<F> fmt::Debug for ValueLazy<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ValueLazy").field(&self.0).finish()
    }
}

impl<F: FnOnce() -> ValueOwned> fmt::Display for ValueLazy<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.as_value(), f)
    }
}

impl<F: FnOnce() -> ValueOwned> LogValue for ValueLazy<F> {
    fn log_value(&self) -> Value<'_> {
        Value::lazy_owned(self)
    }
}

#[cfg(feature = "serde")]
impl<F: FnOnce() -> ValueOwned> serde::Serialize for ValueLazy<F> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.as_value().serialize(serializer)
    }
}

/// A view of a [`Value`] for pattern matching.
///
/// Calling [`ToOwned::to_owned`] on a view copies the view. Use [`Value::to_owned`] on
/// the original value to create a [`ValueOwned`] snapshot.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub enum ValueView<'a> {
    /// The absence of a value.
    None,
    /// A string that may retain a static borrow.
    Str(ValueStr<'a>),
    /// A byte slice value.
    Bytes(&'a [u8]),
    /// A boolean value.
    Bool(bool),
    /// A signed 64-bit integer value.
    I64(i64),
    /// An unsigned 64-bit integer value.
    U64(u64),
    /// A 64-bit floating point value.
    F64(f64),
    /// A signed 128-bit integer value.
    I128(i128),
    /// An unsigned 128-bit integer value.
    U128(u128),
    /// A Unicode scalar value.
    Char(char),
    /// A list value.
    List(Values<'a>),
    /// A map value.
    Map(Fields<'a>),
    /// A lazily debug-formatted value.
    Debug(ValueDebug<&'a dyn fmt::Debug>),
    /// A lazily display-formatted value.
    Display(ValueDisplay<&'a dyn fmt::Display>),
}

impl fmt::Display for ValueView<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ValueView::None => write!(f, "<none>"),
            ValueView::Str(v) => v.fmt(f),
            ValueView::Bytes(v) => {
                // this follows what `bytes` does:
                // https://github.com/tokio-rs/bytes/blob/2256e6dc/src/fmt/debug.rs
                write!(f, "b\"")?;
                for &b in v.iter() {
                    // https://doc.rust-lang.org/reference/tokens.html#byte-escapes
                    if b == b'\n' {
                        write!(f, "\\n")?;
                    } else if b == b'\r' {
                        write!(f, "\\r")?;
                    } else if b == b'\t' {
                        write!(f, "\\t")?;
                    } else if b == b'\\' || b == b'"' {
                        write!(f, "\\{}", b as char)?;
                    } else if b == b'\0' {
                        write!(f, "\\0")?;
                    // ASCII printable
                    } else if (0x20..0x7f).contains(&b) {
                        write!(f, "{}", b as char)?;
                    } else {
                        write!(f, "\\x{:02x}", b)?;
                    }
                }
                write!(f, "\"")?;
                Ok(())
            }
            ValueView::Bool(v) => v.fmt(f),
            ValueView::I64(v) => v.fmt(f),
            ValueView::U64(v) => v.fmt(f),
            ValueView::F64(v) => v.fmt(f),
            ValueView::I128(v) => v.fmt(f),
            ValueView::U128(v) => v.fmt(f),
            ValueView::Char(v) => v.fmt(f),
            ValueView::List(v) => fmt::Display::fmt(v, f),
            ValueView::Map(v) => fmt::Display::fmt(v, f),
            ValueView::Debug(v) => fmt::Display::fmt(v, f),
            ValueView::Display(v) => fmt::Display::fmt(v, f),
        }
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for ValueView<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match &self {
            ValueView::None => serializer.serialize_none(),
            ValueView::Str(v) => v.serialize(serializer),
            ValueView::Bytes(v) => serializer.serialize_bytes(v),
            ValueView::Bool(v) => serializer.serialize_bool(*v),
            ValueView::I64(v) => serializer.serialize_i64(*v),
            ValueView::U64(v) => serializer.serialize_u64(*v),
            ValueView::F64(v) => serializer.serialize_f64(*v),
            ValueView::I128(v) => serializer.serialize_i128(*v),
            ValueView::U128(v) => serializer.serialize_u128(*v),
            ValueView::Char(v) => serializer.serialize_char(*v),
            ValueView::List(v) => v.serialize(serializer),
            ValueView::Map(v) => v.serialize(serializer),
            ValueView::Debug(v) => serializer.collect_str(v),
            ValueView::Display(v) => serializer.collect_str(v),
        }
    }
}

/// A borrowed view of the named values in a [record][crate::record::Record::attributes]
/// or a [map][ValueView::Map].
///
/// Iteration and [visits][Self::visit] preserve all entries in insertion order, including
/// repeated keys. [Lookup][Self::get] returns the last matching value.
///
/// # Examples
///
/// ```
/// use logforth_core::kv::Key;
/// use logforth_core::kv::Value;
/// use logforth_core::record::RecordBuilder;
///
/// let request = [(Key::new("method"), Value::static_str("GET"))];
/// let fields = [(Key::new("http"), Value::map(&request))];
/// let record = RecordBuilder::now().attributes(&fields).build();
///
/// let http = record.attributes().get("http").unwrap().to_map().unwrap();
/// let flat = record.to_builder().attributes(http).build();
/// assert_eq!(
///     flat.attributes().get("method").unwrap().to_str(),
///     Some("GET")
/// );
/// ```
#[derive(Clone, Copy)]
pub struct Fields<'a>(FieldsState<'a>);

#[derive(Clone, Copy)]
enum FieldsState<'a> {
    Borrowed(&'a [(Key<'a>, Value<'a>)]),
    Owned(&'a [(KeyOwned, ValueOwned)]),
}

impl fmt::Debug for Fields<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map()
            .entries(self.iter().map(|(k, v)| (k.as_str(), v)))
            .finish()
    }
}

impl fmt::Display for Fields<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_char('{')?;
        for (index, (k, v)) in self.iter().enumerate() {
            if index != 0 {
                f.write_str(", ")?;
            }
            write_quoted_str(f, k.as_str())?;
            f.write_str(": ")?;
            write_container_value(f, v)?;
        }
        f.write_char('}')
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for Fields<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.iter())
    }
}

impl Default for Fields<'_> {
    fn default() -> Self {
        Self::empty()
    }
}

impl Fields<'_> {
    /// Creates an empty key-value collection.
    pub const fn empty() -> Self {
        Fields(FieldsState::Borrowed(&[]))
    }
}

impl<'a> Fields<'a> {
    /// Returns the number of key-value pairs.
    pub const fn len(&self) -> usize {
        match self.0 {
            FieldsState::Borrowed(p) => p.len(),
            FieldsState::Owned(p) => p.len(),
        }
    }

    /// Returns `true` if there are no key-value pairs.
    pub const fn is_empty(&self) -> bool {
        match self.0 {
            FieldsState::Borrowed(p) => p.is_empty(),
            FieldsState::Owned(p) => p.is_empty(),
        }
    }

    /// Returns an iterator over the key-value pairs.
    pub fn iter(&self) -> FieldsIter<'a> {
        match &self.0 {
            FieldsState::Borrowed(p) => FieldsIter(FieldsIterState::Borrowed(p.iter())),
            FieldsState::Owned(p) => FieldsIter(FieldsIterState::Owned(p.iter())),
        }
    }

    /// Returns the value for `key`, using the last matching entry if duplicate keys exist.
    pub fn get(&self, key: &str) -> Option<Value<'a>> {
        self.iter()
            .rev()
            .find_map(|(k, v)| (k.as_str() == key).then_some(v))
    }

    /// Visits every key-value pair in insertion order with `visitor`.
    ///
    /// # Errors
    ///
    /// Returns the first [`Error`] produced by `visitor` and stops further iteration.
    pub fn visit(&self, visitor: &mut dyn Visitor) -> Result<(), Error> {
        for (k, v) in self.iter() {
            visitor.visit(k, v)?;
        }
        Ok(())
    }
}

impl<'a, 'k: 'a, 'v: 'a> From<&'a [(Key<'k>, Value<'v>)]> for Fields<'a> {
    fn from(entries: &'a [(Key<'k>, Value<'v>)]) -> Self {
        Self(FieldsState::Borrowed(entries))
    }
}

impl<'a> From<&'a [(KeyOwned, ValueOwned)]> for Fields<'a> {
    fn from(entries: &'a [(KeyOwned, ValueOwned)]) -> Self {
        Self(FieldsState::Owned(entries))
    }
}

impl<'a, T, const N: usize> From<&'a [T; N]> for Fields<'a>
where
    Self: From<&'a [T]>,
{
    fn from(entries: &'a [T; N]) -> Self {
        Self::from(entries.as_slice())
    }
}

impl<'a, T> From<&'a Vec<T>> for Fields<'a>
where
    Self: From<&'a [T]>,
{
    fn from(entries: &'a Vec<T>) -> Self {
        Self::from(entries.as_slice())
    }
}

impl<'a> IntoIterator for Fields<'a> {
    type Item = (Key<'a>, Value<'a>);
    type IntoIter = FieldsIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a> IntoIterator for &Fields<'a> {
    type Item = (Key<'a>, Value<'a>);
    type IntoIter = FieldsIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// An iterator over key-value pairs.
#[derive(Clone)]
pub struct FieldsIter<'a>(FieldsIterState<'a>);

#[derive(Clone)]
enum FieldsIterState<'a> {
    Borrowed(slice::Iter<'a, (Key<'a>, Value<'a>)>),
    Owned(slice::Iter<'a, (KeyOwned, ValueOwned)>),
}

impl fmt::Debug for FieldsIter<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map()
            .entries(self.clone().map(|(k, v)| (k.as_str(), v)))
            .finish()
    }
}

impl<'a> Iterator for FieldsIter<'a> {
    type Item = (Key<'a>, Value<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            FieldsIterState::Borrowed(iter) => iter.next().copied(),
            FieldsIterState::Owned(iter) => iter.next().map(|(k, v)| (k.as_key(), v.as_value())),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match &self.0 {
            FieldsIterState::Borrowed(iter) => iter.size_hint(),
            FieldsIterState::Owned(iter) => iter.size_hint(),
        }
    }
}

impl DoubleEndedIterator for FieldsIter<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            FieldsIterState::Borrowed(iter) => iter.next_back().copied(),
            FieldsIterState::Owned(iter) => {
                iter.next_back().map(|(k, v)| (k.as_key(), v.as_value()))
            }
        }
    }
}

impl ExactSizeIterator for FieldsIter<'_> {}

impl std::iter::FusedIterator for FieldsIter<'_> {}
