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
//! Logforth models structured data across three layers:
//! - **Borrowed carriers** ([`Key`], [`Value`], [`KeyValues`]) live on the caller stack; native
//!   logging macros project values into [`Value`] via [`LogValue`].
//! - **Read-only views** ([`KeyView`], [`ValueView`], [`ListValue`], [`MapValue`], [`Visitor`])
//!   unify inspection across borrowed and owned storage without intermediate allocations.
//! - **Owned snapshots** ([`KeyOwned`], [`ValueOwned`]) carry `'static + Send + Sync` structured
//!   trees across thread boundaries and context scopes.
//!
//! [`debug`] and [`display`] wrap owned values or references in [`ValueDebug`] and [`ValueDisplay`]
//! to defer formatting until a field or message argument is rendered.
//! With `std`, `lazy` wraps a closure in a `ValueLazy` for fields or message arguments that are
//! expensive to compute.
//!
//! With `std` and `serde`, `kv::serde` wraps an owned value or reference in a
//! `ValueLazy` that serializes on first access and implements [`LogValue`] when the input is
//! `Send`. With `serde` alone or alongside `std`, `ValueOwned::from_serde` and
//! `ValueOwned::try_from_serde` capture snapshots immediately. Key-value carriers and views also
//! implement `serde::Serialize` with this feature.
//!
//! Iteration over [`KeyValues`] and [`MapValue`] preserves insertion order, while point lookups via
//! [`KeyValues::get`] and [`MapValue::get`] resolve duplicate keys using last-entry-wins order.

use alloc::borrow::Borrow;
use alloc::borrow::Cow;
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::string::ToString;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;
use core::fmt::Write as _;
use core::ops::Deref;
use core::slice;
#[cfg(feature = "std")]
use std::sync::LazyLock;

use crate::error::Error;
use crate::str::RefStr;

#[cfg(feature = "serde")]
mod value_serde;
#[cfg(all(feature = "serde", feature = "std"))]
#[cfg_attr(docsrs, doc(cfg(all(feature = "serde", feature = "std"))))]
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
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub const fn lazy<T, F>(init: F) -> ValueLazy<impl FnOnce() -> ValueOwned>
where
    F: FnOnce() -> T,
    T: Into<ValueOwned>,
{
    ValueLazy::new(move || init().into())
}

/// A visitor that walks structured key-value pairs.
///
/// Implemented automatically for closures of type `FnMut(KeyView, ValueView) -> Result<(), Error>`.
pub trait Visitor {
    /// Visits a single key-value pair.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] if processing the entry fails, stopping further traversal.
    fn visit(&mut self, key: KeyView, value: ValueView) -> Result<(), Error>;
}

impl<F> Visitor for F
where
    F: FnMut(KeyView, ValueView) -> Result<(), Error>,
{
    fn visit(&mut self, key: KeyView, value: ValueView) -> Result<(), Error> {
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

    /// Returns a read-only [`KeyView`] of this key.
    pub const fn view(&self) -> KeyView<'a> {
        KeyView(self.0)
    }

    /// Converts this borrowed key into an owned [`KeyOwned`], preserving `'static` provenance when
    /// available.
    pub fn to_owned(&self) -> KeyOwned {
        self.view().to_owned()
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

impl From<KeyView<'_>> for KeyOwned {
    fn from(k: KeyView<'_>) -> Self {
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

    /// Returns a read-only [`KeyView`] of this owned key.
    pub fn view(&self) -> KeyView<'_> {
        KeyView(RefStr::from(&self.0))
    }
}

/// A read-only view of a key across borrowed and owned key representations.
#[derive(Debug, Clone, Copy, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct KeyView<'a>(RefStr<'a>);

impl Borrow<str> for KeyView<'_> {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for KeyView<'_> {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for KeyView<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for KeyView<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'a> KeyView<'a> {
    /// Converts this view into an owned key.
    pub fn to_owned(&self) -> KeyOwned {
        KeyOwned(self.0.into_cow_static())
    }

    /// Converts this view into a `Cow<'static, str>`.
    pub fn to_cow(&self) -> Cow<'static, str> {
        self.0.into_cow_static()
    }

    /// Returns the key string.
    pub const fn as_str(&self) -> &'a str {
        self.0.get()
    }

    /// Returns the key string if it is `'static`.
    pub const fn to_static_str(&self) -> Option<&'static str> {
        self.0.get_static()
    }
}

/// A value captured through its [`fmt::Debug`] representation.
#[derive(Clone, Copy)]
pub struct DebugValue<'a>(&'a dyn fmt::Debug);

impl<'a> DebugValue<'a> {
    /// Creates a new [`DebugValue`] from a [`fmt::Debug`] reference.
    pub const fn new(d: &'a dyn fmt::Debug) -> Self {
        Self(d)
    }
}

impl fmt::Debug for DebugValue<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

impl fmt::Display for DebugValue<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for DebugValue<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

/// A value captured through its [`fmt::Display`] representation.
#[derive(Clone, Copy)]
pub struct DisplayValue<'a>(&'a dyn fmt::Display);

impl<'a> DisplayValue<'a> {
    /// Creates a new [`DisplayValue`] from a [`fmt::Display`] reference.
    pub const fn new(d: &'a dyn fmt::Display) -> Self {
        Self(d)
    }
}

impl fmt::Debug for DisplayValue<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl fmt::Display for DisplayValue<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for DisplayValue<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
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

fn write_container_value(f: &mut fmt::Formatter<'_>, value: ValueView<'_>) -> fmt::Result {
    match value {
        ValueView::BorrowedStr(v) | ValueView::StaticStr(v) => write_quoted_str(f, v),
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

/// A borrowed view over a list value.
#[derive(Clone, Copy)]
pub struct ListValue<'a>(ListValueState<'a>);

#[derive(Clone, Copy)]
enum ListValueState<'a> {
    Borrowed(&'a [Value<'a>]),
    Owned(&'a [ValueOwned]),
}

impl fmt::Debug for ListValue<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl fmt::Display for ListValue<'_> {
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
impl serde::Serialize for ListValue<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter())
    }
}

impl<'a> ListValue<'a> {
    /// Returns the number of elements.
    pub const fn len(&self) -> usize {
        match self.0 {
            ListValueState::Borrowed(p) => p.len(),
            ListValueState::Owned(p) => p.len(),
        }
    }

    /// Returns `true` if the list is empty.
    pub const fn is_empty(&self) -> bool {
        match self.0 {
            ListValueState::Borrowed(p) => p.is_empty(),
            ListValueState::Owned(p) => p.is_empty(),
        }
    }

    /// Returns an iterator over the list values.
    pub fn iter(&self) -> ListValueIter<'a> {
        match self.0 {
            ListValueState::Borrowed(v) => ListValueIter(ListValueIterState::Borrowed(v.iter())),
            ListValueState::Owned(v) => ListValueIter(ListValueIterState::Owned(v.iter())),
        }
    }
}

impl<'a> IntoIterator for ListValue<'a> {
    type Item = ValueView<'a>;
    type IntoIter = ListValueIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a> IntoIterator for &ListValue<'a> {
    type Item = ValueView<'a>;
    type IntoIter = ListValueIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// An iterator over list values.
#[derive(Clone)]
pub struct ListValueIter<'a>(ListValueIterState<'a>);

#[derive(Clone)]
enum ListValueIterState<'a> {
    Borrowed(slice::Iter<'a, Value<'a>>),
    Owned(slice::Iter<'a, ValueOwned>),
}

impl fmt::Debug for ListValueIter<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.clone()).finish()
    }
}

impl<'a> Iterator for ListValueIter<'a> {
    type Item = ValueView<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            ListValueIterState::Borrowed(v) => v.next().map(Value::view),
            ListValueIterState::Owned(v) => v.next().map(ValueOwned::view),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match &self.0 {
            ListValueIterState::Borrowed(v) => v.size_hint(),
            ListValueIterState::Owned(v) => v.size_hint(),
        }
    }
}

/// A borrowed view over a map value.
#[derive(Clone, Copy)]
pub struct MapValue<'a>(KeyValues<'a>);

impl fmt::Debug for MapValue<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl fmt::Display for MapValue<'_> {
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
impl serde::Serialize for MapValue<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<'a> MapValue<'a> {
    /// Returns the number of key-value pairs.
    pub const fn len(&self) -> usize {
        self.0.len()
    }

    /// Returns `true` if there are no key-value pairs.
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Returns an iterator over the map key-value pairs in insertion order.
    pub fn iter(&self) -> MapValueIter<'a> {
        MapValueIter(self.0.iter())
    }

    /// Returns the value for `key`, using the last matching entry if duplicate keys exist.
    pub fn get(&self, key: &str) -> Option<ValueView<'a>> {
        self.0.get(key)
    }
}

impl<'a> IntoIterator for MapValue<'a> {
    type Item = (KeyView<'a>, ValueView<'a>);
    type IntoIter = MapValueIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a> IntoIterator for &MapValue<'a> {
    type Item = (KeyView<'a>, ValueView<'a>);
    type IntoIter = MapValueIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// An iterator over map key-value pairs.
#[derive(Clone)]
pub struct MapValueIter<'a>(KeyValuesIter<'a>);

impl fmt::Debug for MapValueIter<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl<'a> Iterator for MapValueIter<'a> {
    type Item = (KeyView<'a>, ValueView<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

/// A borrowed value in a key-value pair.
#[derive(Clone, Copy)]
pub struct Value<'a>(ValueState<'a>);

#[derive(Clone, Copy)]
enum ValueState<'a> {
    None,
    Bool(bool),
    I64(i64),
    U64(u64),
    F64(f64),
    I128(i128),
    U128(u128),
    Char(char),
    Str(RefStr<'a>),
    Bytes(&'a [u8]),
    List(&'a [Value<'a>]),
    Map(&'a [(Key<'a>, Value<'a>)]),
    Debug(&'a (dyn fmt::Debug + Sync)),
    Display(&'a (dyn fmt::Display + Sync)),
    Owned(&'a ValueOwned),
    LazyOwned(&'a (dyn Deref<Target = ValueOwned> + Sync)),
}

impl fmt::Debug for Value<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Value").field(&self.view()).finish()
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

impl<'a> Value<'a> {
    /// Creates a borrowed view of this value.
    pub fn view(&self) -> ValueView<'a> {
        match self.0 {
            ValueState::None => ValueView::None,
            ValueState::Bool(b) => ValueView::Bool(b),
            ValueState::I64(i) => ValueView::I64(i),
            ValueState::U64(u) => ValueView::U64(u),
            ValueState::F64(f) => ValueView::F64(f),
            ValueState::I128(i) => ValueView::I128(i),
            ValueState::U128(u) => ValueView::U128(u),
            ValueState::Char(c) => ValueView::Char(c),
            ValueState::Str(RefStr::Static(s)) => ValueView::StaticStr(s),
            ValueState::Str(RefStr::Borrowed(s)) => ValueView::BorrowedStr(s),
            ValueState::Bytes(b) => ValueView::Bytes(b),
            ValueState::List(l) => ValueView::List(ListValue(ListValueState::Borrowed(l))),
            ValueState::Map(m) => ValueView::Map(MapValue(KeyValues::from(m))),
            ValueState::Debug(d) => ValueView::Debug(DebugValue(d)),
            ValueState::Display(d) => ValueView::Display(DisplayValue(d)),
            ValueState::Owned(o) => o.view(),
            ValueState::LazyOwned(v) => (**v).view(),
        }
    }

    /// Converts this borrowed value into an owned [`ValueOwned`].
    pub fn to_owned(&self) -> ValueOwned {
        match self.0 {
            ValueState::Owned(o) => o.clone(),
            ValueState::LazyOwned(v) => (**v).clone(),
            _ => self.view().to_owned(),
        }
    }

    /// Creates a value representing the absence of data.
    pub const fn none() -> Value<'a> {
        Value(ValueState::None)
    }

    /// Creates a value from a borrowed string.
    pub const fn str(s: &'a str) -> Self {
        Value(ValueState::Str(RefStr::Borrowed(s)))
    }

    /// Creates a value from a static string.
    pub const fn static_str(s: &'static str) -> Self {
        Value(ValueState::Str(RefStr::Static(s)))
    }

    /// Creates a value from a byte slice.
    pub const fn bytes(b: &'a [u8]) -> Self {
        Value(ValueState::Bytes(b))
    }

    /// Creates a value from a boolean.
    pub const fn bool(b: bool) -> Self {
        Value(ValueState::Bool(b))
    }

    /// Creates a value from a signed 64-bit integer.
    pub const fn i64(i: i64) -> Self {
        Value(ValueState::I64(i))
    }

    /// Creates a value from an unsigned 64-bit integer.
    pub const fn u64(u: u64) -> Self {
        Value(ValueState::U64(u))
    }

    /// Creates a value from a 64-bit floating point number.
    pub const fn f64(f: f64) -> Self {
        Value(ValueState::F64(f))
    }

    /// Creates a value from a signed 128-bit integer.
    pub const fn i128(i: i128) -> Self {
        Value(ValueState::I128(i))
    }

    /// Creates a value from an unsigned 128-bit integer.
    pub const fn u128(u: u128) -> Self {
        Value(ValueState::U128(u))
    }

    /// Creates a value from a Unicode scalar value.
    pub const fn char(c: char) -> Self {
        Value(ValueState::Char(c))
    }

    /// Creates a value from a borrowed list of values.
    pub const fn list(l: &'a [Value<'a>]) -> Self {
        Value(ValueState::List(l))
    }

    /// Creates a value from a borrowed map of key-value pairs.
    pub const fn map(m: &'a [(Key<'a>, Value<'a>)]) -> Self {
        Value(ValueState::Map(m))
    }

    /// Creates a value that is formatted lazily with [`fmt::Debug`].
    pub const fn debug(d: &'a (dyn fmt::Debug + Sync)) -> Self {
        Value(ValueState::Debug(d))
    }

    /// Creates a value that is formatted lazily with [`fmt::Display`].
    pub const fn display(d: &'a (dyn fmt::Display + Sync)) -> Self {
        Value(ValueState::Display(d))
    }

    /// Creates a value borrowing an owned [`ValueOwned`].
    pub const fn owned(v: &'a ValueOwned) -> Self {
        Value(ValueState::Owned(v))
    }

    /// Creates a value borrowing a lazily initialized [`ValueOwned`].
    ///
    /// Inspection dereferences the source, which can be any `Deref<Target = ValueOwned> + Sync`
    /// type. With `std`, this includes `ValueLazy` from `lazy` with a `Send` initializer.
    /// With both `std` and `serde`, `kv::serde` provides a `ValueLazy` source for
    /// `serde::Serialize + Send` inputs.
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_core::kv::Value;
    /// use logforth_core::kv::ValueOwned;
    ///
    /// let lazy = Box::new(ValueOwned::from("computed"));
    /// let value = Value::lazy_owned(&lazy);
    /// assert_eq!(value.view().to_str(), Some("computed"));
    /// ```
    pub const fn lazy_owned(v: &'a (dyn Deref<Target = ValueOwned> + Sync)) -> Self {
        Value(ValueState::LazyOwned(v))
    }
}

/// A value that can be captured as a borrowed structured [`Value`] for logging.
///
/// Native logging macros use this trait to borrow the value in a field such as `["key" = value]`.
/// [`debug`] and [`display`] defer formatting through [`ValueDebug`] and [`ValueDisplay`]. Both
/// accept owned values or references and implement [`LogValue`] when the input is `Sync`.
/// With `std`, `lazy` creates a `ValueLazy` field from a `Send` initializer. With the `serde`
/// feature enabled, `kv::serde` creates a `ValueLazy` field from a `serde::Serialize + Send` input,
/// including a shared reference to a serializable `Sync` value.
///
/// Custom implementations can expose a scalar with [`Value::str`] or [`Value::u64`], borrow a
/// snapshot with [`Value::owned`] or [`Value::lazy_owned`], or defer formatting with
/// [`Value::debug`] or [`Value::display`].
///
/// Capturing a string through [`LogValue::log_value`] ties its borrow to `&self` and yields
/// [`ValueView::BorrowedStr`]. Pass [`Value::static_str`] explicitly to preserve a string's
/// `'static` lifetime across asynchronous boundaries.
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

impl_scalar_log_value!(core::num::NonZeroI8, |v| Value::i64(i64::from(v.get())));
impl_scalar_log_value!(core::num::NonZeroI16, |v| Value::i64(i64::from(v.get())));
impl_scalar_log_value!(core::num::NonZeroI32, |v| Value::i64(i64::from(v.get())));
impl_scalar_log_value!(core::num::NonZeroI64, |v| Value::i64(v.get()));
impl_scalar_log_value!(core::num::NonZeroI128, |v| Value::i128(v.get()));
impl_scalar_log_value!(core::num::NonZeroIsize, |v| Value::i64(v.get() as i64));
impl_scalar_log_value!(core::num::NonZeroU8, |v| Value::u64(u64::from(v.get())));
impl_scalar_log_value!(core::num::NonZeroU16, |v| Value::u64(u64::from(v.get())));
impl_scalar_log_value!(core::num::NonZeroU32, |v| Value::u64(u64::from(v.get())));
impl_scalar_log_value!(core::num::NonZeroU64, |v| Value::u64(v.get()));
impl_scalar_log_value!(core::num::NonZeroU128, |v| Value::u128(v.get()));
impl_scalar_log_value!(core::num::NonZeroUsize, |v| Value::u64(v.get() as u64));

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

impl<const N: usize> LogValue for [u8; N] {
    fn log_value(&self) -> Value<'_> {
        Value::bytes(self.as_slice())
    }
}

impl LogValue for Vec<u8> {
    fn log_value(&self) -> Value<'_> {
        Value::bytes(self.as_slice())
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

impl LogValue for [Value<'_>] {
    fn log_value(&self) -> Value<'_> {
        Value::list(self)
    }
}

impl<const N: usize> LogValue for [Value<'_>; N] {
    fn log_value(&self) -> Value<'_> {
        Value::list(self.as_slice())
    }
}

impl LogValue for Vec<Value<'_>> {
    fn log_value(&self) -> Value<'_> {
        Value::list(self.as_slice())
    }
}

impl LogValue for [(Key<'_>, Value<'_>)] {
    fn log_value(&self) -> Value<'_> {
        Value::map(self)
    }
}

impl<const N: usize> LogValue for [(Key<'_>, Value<'_>); N] {
    fn log_value(&self) -> Value<'_> {
        Value::map(self.as_slice())
    }
}

impl LogValue for Vec<(Key<'_>, Value<'_>)> {
    fn log_value(&self) -> Value<'_> {
        Value::map(self.as_slice())
    }
}

/// An owned value in a key-value pair.
#[derive(Clone)]
pub struct ValueOwned(ValueOwnedState);

impl fmt::Debug for ValueOwned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ValueOwned").field(&self.view()).finish()
    }
}

impl fmt::Display for ValueOwned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.view(), f)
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
impl_value_owned_from!(core::num::NonZeroI8, |v| Self::i64(i64::from(v.get())));
impl_value_owned_from!(core::num::NonZeroI16, |v| Self::i64(i64::from(v.get())));
impl_value_owned_from!(core::num::NonZeroI32, |v| Self::i64(i64::from(v.get())));
impl_value_owned_from!(core::num::NonZeroI64, |v| Self::i64(v.get()));
impl_value_owned_from!(core::num::NonZeroI128, |v| Self::i128(v.get()));
impl_value_owned_from!(core::num::NonZeroIsize, |v| Self::i64(v.get() as i64));
impl_value_owned_from!(core::num::NonZeroU8, |v| Self::u64(u64::from(v.get())));
impl_value_owned_from!(core::num::NonZeroU16, |v| Self::u64(u64::from(v.get())));
impl_value_owned_from!(core::num::NonZeroU32, |v| Self::u64(u64::from(v.get())));
impl_value_owned_from!(core::num::NonZeroU64, |v| Self::u64(v.get()));
impl_value_owned_from!(core::num::NonZeroU128, |v| Self::u128(v.get()));
impl_value_owned_from!(core::num::NonZeroUsize, |v| Self::u64(v.get() as u64));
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

impl From<ValueView<'_>> for ValueOwned {
    fn from(v: ValueView<'_>) -> Self {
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
        self.view().serialize(serializer)
    }
}

impl ValueOwned {
    /// Creates a borrowed view of this owned value.
    pub fn view(&self) -> ValueView<'_> {
        match &self.0 {
            ValueOwnedState::None => ValueView::None,
            ValueOwnedState::Bool(b) => ValueView::Bool(*b),
            ValueOwnedState::I64(i) => ValueView::I64(*i),
            ValueOwnedState::U64(u) => ValueView::U64(*u),
            ValueOwnedState::F64(f) => ValueView::F64(*f),
            ValueOwnedState::I128(i) => ValueView::I128(*i),
            ValueOwnedState::U128(u) => ValueView::U128(*u),
            ValueOwnedState::Char(c) => ValueView::Char(*c),
            ValueOwnedState::Str(Cow::Borrowed(s)) => ValueView::StaticStr(s),
            ValueOwnedState::Str(Cow::Owned(s)) => ValueView::BorrowedStr(s.as_str()),
            ValueOwnedState::Bytes(b) => ValueView::Bytes(b),
            ValueOwnedState::List(l) => ValueView::List(ListValue(ListValueState::Owned(l))),
            ValueOwnedState::Map(m) => ValueView::Map(MapValue(KeyValues::from(m.as_ref()))),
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
/// With a `Sync` input that implements [`fmt::Debug`], the adapter implements [`LogValue`].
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

impl<T: fmt::Debug + Sync> LogValue for ValueDebug<T> {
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
/// With a `Sync` input that implements [`fmt::Display`], the adapter implements [`LogValue`].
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

impl<T: fmt::Display + Sync> LogValue for ValueDisplay<T> {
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
/// through its [`ValueView`]. Debug formatting does not invoke the initializer. With a `Send`
/// initializer, the value implements [`LogValue`] for structured fields.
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
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub struct ValueLazy<F = fn() -> ValueOwned>(LazyLock<ValueOwned, F>);

#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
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
    /// assert_eq!(ATTEMPTS.view().to_u64(), Some(3));
    /// ```
    pub const fn new(init: F) -> Self {
        Self(LazyLock::new(init))
    }
}

#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
impl<F: FnOnce() -> ValueOwned> Deref for ValueLazy<F> {
    type Target = ValueOwned;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
impl<F> fmt::Debug for ValueLazy<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ValueLazy").field(&self.0).finish()
    }
}

#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
impl<F: FnOnce() -> ValueOwned> fmt::Display for ValueLazy<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.view(), f)
    }
}

#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
impl<F: FnOnce() -> ValueOwned + Send> LogValue for ValueLazy<F> {
    fn log_value(&self) -> Value<'_> {
        Value::lazy_owned(self)
    }
}

#[cfg(feature = "serde")]
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
impl<F: FnOnce() -> ValueOwned> serde::Serialize for ValueLazy<F> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.view().serialize(serializer)
    }
}

/// A borrowed view of a value.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub enum ValueView<'a> {
    /// The absence of a value.
    None,
    /// A borrowed string value.
    BorrowedStr(&'a str),
    /// A static string value.
    StaticStr(&'static str),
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
    List(ListValue<'a>),
    /// A map value.
    Map(MapValue<'a>),
    /// A lazily debug-formatted value.
    Debug(DebugValue<'a>),
    /// A lazily display-formatted value.
    Display(DisplayValue<'a>),
}

impl fmt::Display for ValueView<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ValueView::None => write!(f, "<none>"),
            ValueView::BorrowedStr(v) => v.fmt(f),
            ValueView::StaticStr(v) => v.fmt(f),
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
            ValueView::BorrowedStr(v) => serializer.serialize_str(v),
            ValueView::StaticStr(v) => serializer.serialize_str(v),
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

impl ValueView<'_> {
    /// Converts this view into an owned value.
    pub fn to_owned(&self) -> ValueOwned {
        match self {
            Self::None => ValueOwned::none(),
            Self::BorrowedStr(s) => ValueOwned::str((*s).to_owned()),
            Self::StaticStr(s) => ValueOwned::str(*s),
            Self::Bytes(b) => ValueOwned::bytes(*b),
            Self::Bool(b) => ValueOwned::bool(*b),
            Self::I64(i) => ValueOwned::i64(*i),
            Self::U64(u) => ValueOwned::u64(*u),
            Self::F64(f) => ValueOwned::f64(*f),
            Self::I128(i) => ValueOwned::i128(*i),
            Self::U128(u) => ValueOwned::u128(*u),
            Self::Char(c) => ValueOwned::char(*c),
            Self::List(l) => ValueOwned::list(l.iter().map(|v| v.to_owned())),
            Self::Map(m) => ValueOwned::map(m.iter().map(|(k, v)| (k.to_owned(), v.to_owned()))),
            Self::Debug(d) => ValueOwned::str(format!("{d:?}")),
            Self::Display(d) => ValueOwned::str(d.to_string()),
        }
    }
}

impl<'a> ValueView<'a> {
    /// Returns `true` if this view is [`ValueView::None`].
    pub const fn is_none(&self) -> bool {
        matches!(self, ValueView::None)
    }

    /// Returns this view as a `bool` if it is [`ValueView::Bool`].
    pub const fn to_bool(&self) -> Option<bool> {
        if let ValueView::Bool(b) = self {
            Some(*b)
        } else {
            None
        }
    }

    /// Returns this view as an `i64` if it is an integer within `i64::MIN..=i64::MAX`.
    pub const fn to_i64(&self) -> Option<i64> {
        match *self {
            ValueView::I64(i) => Some(i),
            ValueView::U64(u) if u <= i64::MAX as u64 => Some(u as i64),
            ValueView::I128(i) if i >= i64::MIN as i128 && i <= i64::MAX as i128 => Some(i as i64),
            ValueView::U128(u) if u <= i64::MAX as u128 => Some(u as i64),
            _ => None,
        }
    }

    /// Returns this view as a `u64` if it is a non-negative integer within `0..=u64::MAX`.
    pub const fn to_u64(&self) -> Option<u64> {
        match *self {
            ValueView::U64(u) => Some(u),
            ValueView::I64(i) if i >= 0 => Some(i as u64),
            ValueView::I128(i) if i >= 0 && i <= u64::MAX as i128 => Some(i as u64),
            ValueView::U128(u) if u <= u64::MAX as u128 => Some(u as u64),
            _ => None,
        }
    }

    /// Returns this view as an `f64` if it is [`ValueView::F64`].
    ///
    /// Integer variants are not coerced to `f64`.
    pub const fn to_f64(&self) -> Option<f64> {
        if let ValueView::F64(f) = self {
            Some(*f)
        } else {
            None
        }
    }

    /// Returns this view as an `i128` if it is an integer within `i128::MIN..=i128::MAX`.
    pub const fn to_i128(&self) -> Option<i128> {
        match *self {
            ValueView::I128(i) => Some(i),
            ValueView::I64(i) => Some(i as i128),
            ValueView::U64(u) => Some(u as i128),
            ValueView::U128(u) if u <= i128::MAX as u128 => Some(u as i128),
            _ => None,
        }
    }

    /// Returns this view as a `u128` if it is a non-negative integer within `0..=u128::MAX`.
    pub const fn to_u128(&self) -> Option<u128> {
        match *self {
            ValueView::U128(u) => Some(u),
            ValueView::U64(u) => Some(u as u128),
            ValueView::I64(i) if i >= 0 => Some(i as u128),
            ValueView::I128(i) if i >= 0 => Some(i as u128),
            _ => None,
        }
    }

    /// Returns this view as a `char` if it is [`ValueView::Char`].
    pub const fn to_char(&self) -> Option<char> {
        if let ValueView::Char(c) = self {
            Some(*c)
        } else {
            None
        }
    }

    /// Returns this view as a string slice if it is [`ValueView::BorrowedStr`] or
    /// [`ValueView::StaticStr`].
    pub const fn to_str(&self) -> Option<&'a str> {
        if let ValueView::BorrowedStr(s) = self {
            Some(*s)
        } else if let ValueView::StaticStr(s) = self {
            Some(*s)
        } else {
            None
        }
    }

    /// Returns this view as a `'static` string slice if it is [`ValueView::StaticStr`].
    pub const fn to_static_str(&self) -> Option<&'static str> {
        if let ValueView::StaticStr(s) = self {
            Some(*s)
        } else {
            None
        }
    }

    /// Returns this view as a byte slice if it is [`ValueView::Bytes`].
    pub const fn to_bytes(&self) -> Option<&'a [u8]> {
        if let ValueView::Bytes(b) = self {
            Some(*b)
        } else {
            None
        }
    }

    /// Returns this view as a [`DisplayValue`] if it is [`ValueView::Display`].
    pub const fn to_display(&self) -> Option<DisplayValue<'a>> {
        if let ValueView::Display(d) = self {
            Some(*d)
        } else {
            None
        }
    }

    /// Returns this view as a [`ListValue`] if it is [`ValueView::List`].
    pub const fn to_list(&self) -> Option<ListValue<'a>> {
        if let ValueView::List(l) = self {
            Some(*l)
        } else {
            None
        }
    }

    /// Returns this view as a [`MapValue`] if it is [`ValueView::Map`].
    pub const fn to_map(&self) -> Option<MapValue<'a>> {
        if let ValueView::Map(m) = self {
            Some(*m)
        } else {
            None
        }
    }

    /// Returns this view as a [`DebugValue`] if it is [`ValueView::Debug`].
    pub const fn to_debug(&self) -> Option<DebugValue<'a>> {
        if let ValueView::Debug(d) = self {
            Some(*d)
        } else {
            None
        }
    }
}

/// A collection of key-value pairs.
#[derive(Clone, Copy)]
pub struct KeyValues<'a>(KeyValuesState<'a>);

#[derive(Clone, Copy)]
enum KeyValuesState<'a> {
    Borrowed(&'a [(Key<'a>, Value<'a>)]),
    Owned(&'a [(KeyOwned, ValueOwned)]),
}

impl fmt::Debug for KeyValues<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map()
            .entries(self.iter().map(|(k, v)| (k.as_str(), v)))
            .finish()
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for KeyValues<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.iter())
    }
}

impl Default for KeyValues<'_> {
    fn default() -> Self {
        Self::empty()
    }
}

impl KeyValues<'_> {
    /// Creates an empty key-value collection.
    pub const fn empty() -> Self {
        KeyValues(KeyValuesState::Borrowed(&[]))
    }
}

impl<'a> KeyValues<'a> {
    /// Returns the number of key-value pairs.
    pub const fn len(&self) -> usize {
        match self.0 {
            KeyValuesState::Borrowed(p) => p.len(),
            KeyValuesState::Owned(p) => p.len(),
        }
    }

    /// Returns `true` if there are no key-value pairs.
    pub const fn is_empty(&self) -> bool {
        match self.0 {
            KeyValuesState::Borrowed(p) => p.is_empty(),
            KeyValuesState::Owned(p) => p.is_empty(),
        }
    }

    /// Returns an iterator over the key-value pairs.
    pub fn iter(&self) -> KeyValuesIter<'a> {
        match &self.0 {
            KeyValuesState::Borrowed(p) => KeyValuesIter(KeyValuesIterState::Borrowed(p.iter())),
            KeyValuesState::Owned(p) => KeyValuesIter(KeyValuesIterState::Owned(p.iter())),
        }
    }

    /// Returns the value for `key`, using the last matching entry if duplicate keys exist.
    pub fn get(&self, key: &str) -> Option<ValueView<'a>> {
        match self.0 {
            KeyValuesState::Borrowed(p) => p
                .iter()
                .rev()
                .find_map(|(k, v)| (k.view().as_str() == key).then(|| v.view())),
            KeyValuesState::Owned(p) => p
                .iter()
                .rev()
                .find_map(|(k, v)| (k.view().as_str() == key).then(|| v.view())),
        }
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

impl<'a> From<&'a [(Key<'a>, Value<'a>)]> for KeyValues<'a> {
    fn from(kvs: &'a [(Key<'a>, Value<'a>)]) -> Self {
        Self(KeyValuesState::Borrowed(kvs))
    }
}

impl<'a> From<&'a [(KeyOwned, ValueOwned)]> for KeyValues<'a> {
    fn from(kvs: &'a [(KeyOwned, ValueOwned)]) -> Self {
        Self(KeyValuesState::Owned(kvs))
    }
}

impl<'a, const N: usize> From<&'a [(Key<'a>, Value<'a>); N]> for KeyValues<'a> {
    fn from(kvs: &'a [(Key<'a>, Value<'a>); N]) -> Self {
        Self::from(kvs.as_slice())
    }
}

impl<'a, const N: usize> From<&'a [(KeyOwned, ValueOwned); N]> for KeyValues<'a> {
    fn from(kvs: &'a [(KeyOwned, ValueOwned); N]) -> Self {
        Self::from(kvs.as_slice())
    }
}

impl<'a> From<&'a Vec<(Key<'a>, Value<'a>)>> for KeyValues<'a> {
    fn from(kvs: &'a Vec<(Key<'a>, Value<'a>)>) -> Self {
        Self::from(kvs.as_slice())
    }
}

impl<'a> From<&'a Vec<(KeyOwned, ValueOwned)>> for KeyValues<'a> {
    fn from(kvs: &'a Vec<(KeyOwned, ValueOwned)>) -> Self {
        Self::from(kvs.as_slice())
    }
}

impl<'a> IntoIterator for KeyValues<'a> {
    type Item = (KeyView<'a>, ValueView<'a>);
    type IntoIter = KeyValuesIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a> IntoIterator for &KeyValues<'a> {
    type Item = (KeyView<'a>, ValueView<'a>);
    type IntoIter = KeyValuesIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// An iterator over key-value pairs.
#[derive(Clone)]
pub struct KeyValuesIter<'a>(KeyValuesIterState<'a>);

#[derive(Clone)]
enum KeyValuesIterState<'a> {
    Borrowed(slice::Iter<'a, (Key<'a>, Value<'a>)>),
    Owned(slice::Iter<'a, (KeyOwned, ValueOwned)>),
}

impl fmt::Debug for KeyValuesIter<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map()
            .entries(self.clone().map(|(k, v)| (k.as_str(), v)))
            .finish()
    }
}

impl<'a> Iterator for KeyValuesIter<'a> {
    type Item = (KeyView<'a>, ValueView<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            KeyValuesIterState::Borrowed(iter) => iter.next().map(|(k, v)| (k.view(), v.view())),
            KeyValuesIterState::Owned(iter) => iter.next().map(|(k, v)| (k.view(), v.view())),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match &self.0 {
            KeyValuesIterState::Borrowed(iter) => iter.size_hint(),
            KeyValuesIterState::Owned(iter) => iter.size_hint(),
        }
    }
}
