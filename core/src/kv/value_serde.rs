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
use std::fmt::Write as _;

use serde::Serialize;
use serde::ser;
use serde::ser::Error as _;

use crate::error::Error;
use crate::kv::KeyOwned;
use crate::kv::ValueLazy;
use crate::kv::ValueOwned;
use crate::kv::ValueOwnedState;

impl ValueOwned {
    /// Immediately serializes the borrowed value into an owned snapshot.
    ///
    /// A serialization failure returns the string `"<serde error: {message}>"` instead of
    /// panicking.
    ///
    /// Non-string map keys use the [`Value`][crate::kv::Value] `Display` representation.
    /// For example, `1` becomes `"1"` and `None` becomes `"<none>"`. This conversion is lossy and
    /// can collide with string keys of the same spelling.
    /// [`Fields::get`][crate::kv::Fields::get] returns the value of the last matching entry.
    pub fn from_serde(value: &(impl Serialize + ?Sized)) -> Self {
        Self::try_from_serde(value)
            .unwrap_or_else(|err| Self::str(format!("<serde error: {}>", err.message())))
    }

    /// Immediately serializes the borrowed value into a [`ValueOwned`] snapshot.
    ///
    /// Non-string map keys use the [`Value`][crate::kv::Value] `Display` representation.
    /// For example, `1` becomes `"1"` and `None` becomes `"<none>"`. This conversion is lossy and
    /// can collide with string keys of the same spelling.
    /// [`Fields::get`][crate::kv::Fields::get] returns the value of the last matching entry.
    ///
    /// # Errors
    ///
    /// Returns an error if the value fails to serialize.
    ///
    /// # Examples
    ///
    /// ```
    /// use logforth_core::kv::ValueOwned;
    ///
    /// let snapshot = ValueOwned::try_from_serde("ready").unwrap();
    /// assert_eq!(snapshot.as_value().to_str(), Some("ready"));
    /// ```
    pub fn try_from_serde(value: &(impl Serialize + ?Sized)) -> Result<Self, Error> {
        value.serialize(Snapshot).map_err(|err| Error::new(err.0))
    }
}

/// Defers serialization of a [`serde::Serialize`](::serde::Serialize) value until first access.
///
/// Pass `value` directly or `&value` to borrow it without moving it. The result implements
/// [`LogValue`][crate::kv::LogValue].
///
/// The first dereference or display serializes the value through [`ValueOwned::from_serde`].
/// Serialization errors yield the string `"<serde error: {message}>"`. For an eager snapshot,
/// use [`ValueOwned::from_serde`] or [`ValueOwned::try_from_serde`].
///
/// Non-string map keys use the [`Value`][crate::kv::Value] `Display` representation. For
/// example, `1` becomes `"1"` and `None` becomes `"<none>"`. This conversion is lossy and can
/// collide with string keys of the same spelling. [`Fields::get`][crate::kv::Fields::get]
/// returns the value of the last matching entry.
///
/// # Examples
///
/// ```
/// use logforth_core::kv;
///
/// let field = kv::serde([2, 3]);
/// assert_eq!(field.to_string(), "[2, 3]");
/// ```
pub const fn serde<T: Serialize>(value: T) -> ValueLazy<impl FnOnce() -> ValueOwned> {
    ValueLazy::new(move || ValueOwned::from_serde(&value))
}

#[derive(Debug)]
struct SnapshotError(String);

impl fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SnapshotError {}

impl ser::Error for SnapshotError {
    fn custom<T: fmt::Display>(message: T) -> Self {
        Self(message.to_string())
    }
}

macro_rules! serialize_scalar {
    ($method:ident, $ty:ty) => {
        fn $method(self, value: $ty) -> Result<ValueOwned, SnapshotError> {
            Ok(ValueOwned::from(value))
        }
    };
}

struct Snapshot;

impl ser::Serializer for Snapshot {
    type Ok = ValueOwned;
    type Error = SnapshotError;
    type SerializeSeq = List;
    type SerializeTuple = List;
    type SerializeTupleStruct = List;
    type SerializeTupleVariant = List;
    type SerializeMap = Map;
    type SerializeStruct = Struct;
    type SerializeStructVariant = Struct;

    serialize_scalar!(serialize_bool, bool);
    serialize_scalar!(serialize_char, char);
    serialize_scalar!(serialize_i8, i8);
    serialize_scalar!(serialize_i16, i16);
    serialize_scalar!(serialize_i32, i32);
    serialize_scalar!(serialize_i64, i64);
    serialize_scalar!(serialize_i128, i128);
    serialize_scalar!(serialize_u8, u8);
    serialize_scalar!(serialize_u16, u16);
    serialize_scalar!(serialize_u32, u32);
    serialize_scalar!(serialize_u64, u64);
    serialize_scalar!(serialize_u128, u128);
    serialize_scalar!(serialize_f32, f32);
    serialize_scalar!(serialize_f64, f64);

    fn serialize_str(self, value: &str) -> Result<ValueOwned, SnapshotError> {
        Ok(ValueOwned::str(value.to_owned()))
    }

    fn serialize_bytes(self, value: &[u8]) -> Result<ValueOwned, SnapshotError> {
        Ok(ValueOwned::bytes(value))
    }

    fn collect_str<T: fmt::Display + ?Sized>(self, value: &T) -> Result<ValueOwned, SnapshotError> {
        let mut text = String::new();
        write!(text, "{value}").map_err(SnapshotError::custom)?;
        Ok(ValueOwned::str(text))
    }

    fn serialize_none(self) -> Result<ValueOwned, SnapshotError> {
        Ok(ValueOwned::none())
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<ValueOwned, SnapshotError> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<ValueOwned, SnapshotError> {
        Ok(ValueOwned::none())
    }

    fn serialize_unit_struct(self, name: &'static str) -> Result<ValueOwned, SnapshotError> {
        Ok(ValueOwned::str(name))
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
    ) -> Result<ValueOwned, SnapshotError> {
        Ok(ValueOwned::str(variant))
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<ValueOwned, SnapshotError> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<ValueOwned, SnapshotError> {
        Ok(with_variant(Some(variant), value.serialize(self)?))
    }

    fn serialize_seq(self, len: Option<usize>) -> Result<List, SnapshotError> {
        Ok(List::new(len.unwrap_or_default(), None))
    }

    fn serialize_tuple(self, len: usize) -> Result<List, SnapshotError> {
        Ok(List::new(len, None))
    }

    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        len: usize,
    ) -> Result<List, SnapshotError> {
        Ok(List::new(len, None))
    }

    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<List, SnapshotError> {
        Ok(List::new(len, Some(variant)))
    }

    fn serialize_map(self, len: Option<usize>) -> Result<Map, SnapshotError> {
        Ok(Map {
            fields: Struct::new(len.unwrap_or_default(), None),
            pending_key: None,
        })
    }

    fn serialize_struct(self, _name: &'static str, len: usize) -> Result<Struct, SnapshotError> {
        Ok(Struct::new(len, None))
    }

    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _index: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Struct, SnapshotError> {
        Ok(Struct::new(len, Some(variant)))
    }
}

fn with_variant(variant: Option<&'static str>, payload: ValueOwned) -> ValueOwned {
    match variant {
        Some(name) => ValueOwned::map([(KeyOwned::from(name), payload)]),
        None => payload,
    }
}

struct Collector<T> {
    items: Vec<T>,
    variant: Option<&'static str>,
}

impl<T> Collector<T> {
    fn new(len: usize, variant: Option<&'static str>) -> Self {
        Self {
            items: Vec::with_capacity(len),
            variant,
        }
    }
}

type List = Collector<ValueOwned>;

macro_rules! impl_list {
    ($trait:ident, $method:ident) => {
        impl ser::$trait for List {
            type Ok = ValueOwned;
            type Error = SnapshotError;

            fn $method<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), SnapshotError> {
                self.items.push(value.serialize(Snapshot)?);
                Ok(())
            }

            fn end(self) -> Result<ValueOwned, SnapshotError> {
                Ok(with_variant(self.variant, ValueOwned::list(self.items)))
            }
        }
    };
}

impl_list!(SerializeSeq, serialize_element);
impl_list!(SerializeTuple, serialize_element);
impl_list!(SerializeTupleStruct, serialize_field);
impl_list!(SerializeTupleVariant, serialize_field);

type Struct = Collector<(KeyOwned, ValueOwned)>;

impl Struct {
    fn push(
        &mut self,
        key: KeyOwned,
        value: &(impl Serialize + ?Sized),
    ) -> Result<(), SnapshotError> {
        self.items.push((key, value.serialize(Snapshot)?));
        Ok(())
    }

    fn finish(self) -> ValueOwned {
        with_variant(self.variant, ValueOwned::map(self.items))
    }
}

macro_rules! impl_struct {
    ($trait:ident) => {
        impl ser::$trait for Struct {
            type Ok = ValueOwned;
            type Error = SnapshotError;

            fn serialize_field<T: Serialize + ?Sized>(
                &mut self,
                key: &'static str,
                value: &T,
            ) -> Result<(), SnapshotError> {
                self.push(KeyOwned::from(key), value)
            }

            fn end(self) -> Result<ValueOwned, SnapshotError> {
                Ok(self.finish())
            }
        }
    };
}

impl_struct!(SerializeStruct);
impl_struct!(SerializeStructVariant);

struct Map {
    fields: Struct,
    pending_key: Option<KeyOwned>,
}

impl ser::SerializeMap for Map {
    type Ok = ValueOwned;
    type Error = SnapshotError;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<(), SnapshotError> {
        self.pending_key = Some(match key.serialize(Snapshot)? {
            ValueOwned(ValueOwnedState::Str(text)) => KeyOwned::from(text),
            other => KeyOwned::from(other.to_string()),
        });
        Ok(())
    }

    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<(), SnapshotError> {
        let key = self
            .pending_key
            .take()
            .ok_or_else(|| SnapshotError::custom("missing map key"))?;
        self.fields.push(key, value)
    }

    fn end(self) -> Result<ValueOwned, SnapshotError> {
        Ok(self.fields.finish())
    }
}
