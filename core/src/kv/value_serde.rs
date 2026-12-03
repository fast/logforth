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
use std::ops::Deref;
use std::sync::OnceLock;

use crate::Error;
use crate::kv::KeyOwned;
use crate::kv::LogValue;
use crate::kv::Value;
use crate::kv::ValueOwned;
use crate::kv::ValueOwnedState;

impl ValueOwned {
    /// Immediately serializes the borrowed value into an owned snapshot.
    ///
    /// A serialization failure returns the string `"<serde error: {message}>"` instead of
    /// panicking.
    pub fn from_serde(value: &(impl ::serde::Serialize + ?Sized)) -> Self {
        Self::try_from_serde(value)
            .unwrap_or_else(|err| Self::str(format!("<serde error: {}>", err.message())))
    }

    /// Immediately serializes the borrowed value into a [`ValueOwned`] snapshot.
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
    /// assert_eq!(snapshot.view().to_str(), Some("ready"));
    /// ```
    pub fn try_from_serde(value: &(impl ::serde::Serialize + ?Sized)) -> Result<Self, Error> {
        value.serialize(ValueSerializer).map_err(|err| err.0)
    }
}

/// Borrows a serializable value and caches its owned snapshot on first inspection.
///
/// # Examples
///
/// ```
/// use logforth_core::kv;
///
/// let field = kv::serde(&[2, 3]);
/// assert_eq!(field.view().to_string(), "[2, 3]");
/// ```
pub const fn serde<T: ::serde::Serialize + ?Sized>(value: &T) -> ValueSerde<'_, T> {
    ValueSerde::new(value)
}

/// A borrowed [`serde::Serialize`](::serde::Serialize) value for lazy structured logging.
///
/// The first dereference serializes the value and caches the [`ValueOwned`] snapshot.
/// If serialization fails, the snapshot contains the string `"<serde error: {message}>"`.
/// When `T: Sync`, [`LogValue`] lets dispatches share this snapshot and defers
/// serialization until a dispatch inspects the field. For an eager snapshot, use
/// [`ValueOwned::from_serde`] or [`ValueOwned::try_from_serde`].
///
/// # Examples
///
/// ```
/// use logforth_core::kv::LogValue;
/// use logforth_core::kv::ValueSerde;
///
/// let field = ValueSerde::new(&[2, 3]);
/// let list = field.log_value().view().to_list().unwrap();
/// assert_eq!(list.iter().next().unwrap().to_i64(), Some(2));
/// assert_eq!(field.view().to_list().unwrap().len(), 2);
/// ```
pub struct ValueSerde<'a, T: ::serde::Serialize + ?Sized> {
    value: &'a T,
    cache: OnceLock<ValueOwned>,
}

impl<'a, T: ::serde::Serialize + ?Sized> ValueSerde<'a, T> {
    /// Creates an adapter that borrows the value without serializing it.
    pub const fn new(value: &'a T) -> Self {
        Self {
            value,
            cache: OnceLock::new(),
        }
    }
}

impl<T: ::serde::Serialize + ?Sized> Deref for ValueSerde<'_, T> {
    type Target = ValueOwned;

    fn deref(&self) -> &Self::Target {
        self.cache
            .get_or_init(|| ValueOwned::from_serde(self.value))
    }
}

impl<T: ::serde::Serialize + ?Sized> fmt::Debug for ValueSerde<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ValueSerde")
            .field("value", &"<serialized>")
            .finish()
    }
}

impl<T: ::serde::Serialize + Sync + ?Sized> LogValue for ValueSerde<'_, T> {
    fn log_value(&self) -> Value<'_> {
        Value::lazy_owned(self)
    }
}

#[derive(Debug)]
struct ValueError(Error);

impl fmt::Display for ValueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl std::error::Error for ValueError {}

impl ::serde::ser::Error for ValueError {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Self(Error::new(msg.to_string()))
    }
}

struct ValueSerializer;

struct ValueSerializeSeq {
    values: Vec<ValueOwned>,
}

struct ValueSerializeTupleVariant {
    variant: &'static str,
    values: Vec<ValueOwned>,
}

struct ValueSerializeMap {
    key: Option<KeyOwned>,
    entries: Vec<(KeyOwned, ValueOwned)>,
}

struct ValueSerializeStruct {
    entries: Vec<(KeyOwned, ValueOwned)>,
}

struct ValueSerializeStructVariant {
    variant: &'static str,
    entries: Vec<(KeyOwned, ValueOwned)>,
}

impl ::serde::Serializer for ValueSerializer {
    type Ok = ValueOwned;
    type Error = ValueError;
    type SerializeSeq = ValueSerializeSeq;
    type SerializeTuple = ValueSerializeSeq;
    type SerializeTupleStruct = ValueSerializeSeq;
    type SerializeTupleVariant = ValueSerializeTupleVariant;
    type SerializeMap = ValueSerializeMap;
    type SerializeStruct = ValueSerializeStruct;
    type SerializeStructVariant = ValueSerializeStructVariant;

    fn serialize_bool(self, v: bool) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::bool(v))
    }

    fn serialize_i8(self, v: i8) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::i64(i64::from(v)))
    }

    fn serialize_i16(self, v: i16) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::i64(i64::from(v)))
    }

    fn serialize_i32(self, v: i32) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::i64(i64::from(v)))
    }

    fn serialize_i64(self, v: i64) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::i64(v))
    }

    fn serialize_i128(self, v: i128) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::i128(v))
    }

    fn serialize_u8(self, v: u8) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::u64(u64::from(v)))
    }

    fn serialize_u16(self, v: u16) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::u64(u64::from(v)))
    }

    fn serialize_u32(self, v: u32) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::u64(u64::from(v)))
    }

    fn serialize_u64(self, v: u64) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::u64(v))
    }

    fn serialize_u128(self, v: u128) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::u128(v))
    }

    fn serialize_f32(self, v: f32) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::f64(f64::from(v)))
    }

    fn serialize_f64(self, v: f64) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::f64(v))
    }

    fn serialize_char(self, v: char) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::char(v))
    }

    fn serialize_str(self, v: &str) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::str(v.to_owned()))
    }

    fn serialize_bytes(self, v: &[u8]) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::bytes(v))
    }

    fn serialize_none(self) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::none())
    }

    fn serialize_some<T: ::serde::Serialize + ?Sized>(
        self,
        value: &T,
    ) -> Result<Self::Ok, Self::Error> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::none())
    }

    fn serialize_unit_struct(self, name: &'static str) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::str(name))
    }

    fn serialize_unit_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
    ) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::str(variant))
    }

    fn serialize_newtype_struct<T: ::serde::Serialize + ?Sized>(
        self,
        _: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Self::Error> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: ::serde::Serialize + ?Sized>(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::map([(
            KeyOwned::new(variant),
            value.serialize(ValueSerializer)?,
        )]))
    }

    fn serialize_seq(self, len: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> {
        Ok(ValueSerializeSeq {
            values: Vec::with_capacity(len.unwrap_or(0)),
        })
    }

    fn serialize_tuple(self, len: usize) -> Result<Self::SerializeTuple, Self::Error> {
        Ok(ValueSerializeSeq {
            values: Vec::with_capacity(len),
        })
    }

    fn serialize_tuple_struct(
        self,
        _: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleStruct, Self::Error> {
        Ok(ValueSerializeSeq {
            values: Vec::with_capacity(len),
        })
    }

    fn serialize_tuple_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeTupleVariant, Self::Error> {
        Ok(ValueSerializeTupleVariant {
            variant,
            values: Vec::with_capacity(len),
        })
    }

    fn serialize_map(self, len: Option<usize>) -> Result<Self::SerializeMap, Self::Error> {
        Ok(ValueSerializeMap {
            key: None,
            entries: Vec::with_capacity(len.unwrap_or(0)),
        })
    }

    fn serialize_struct(
        self,
        _: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        Ok(ValueSerializeStruct {
            entries: Vec::with_capacity(len),
        })
    }

    fn serialize_struct_variant(
        self,
        _: &'static str,
        _: u32,
        variant: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStructVariant, Self::Error> {
        Ok(ValueSerializeStructVariant {
            variant,
            entries: Vec::with_capacity(len),
        })
    }

    fn collect_str<T: ?Sized + fmt::Display>(self, value: &T) -> Result<Self::Ok, Self::Error> {
        let mut buf = String::new();
        write!(&mut buf, "{value}").map_err(::serde::ser::Error::custom)?;
        Ok(ValueOwned::str(buf))
    }
}

impl ::serde::ser::SerializeSeq for ValueSerializeSeq {
    type Ok = ValueOwned;
    type Error = ValueError;

    fn serialize_element<T: ::serde::Serialize + ?Sized>(
        &mut self,
        value: &T,
    ) -> Result<(), Self::Error> {
        self.values.push(value.serialize(ValueSerializer)?);
        Ok(())
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::list(self.values))
    }
}

impl ::serde::ser::SerializeTuple for ValueSerializeSeq {
    type Ok = ValueOwned;
    type Error = ValueError;

    fn serialize_element<T: ::serde::Serialize + ?Sized>(
        &mut self,
        value: &T,
    ) -> Result<(), Self::Error> {
        self.values.push(value.serialize(ValueSerializer)?);
        Ok(())
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::list(self.values))
    }
}

impl ::serde::ser::SerializeTupleStruct for ValueSerializeSeq {
    type Ok = ValueOwned;
    type Error = ValueError;

    fn serialize_field<T: ::serde::Serialize + ?Sized>(
        &mut self,
        value: &T,
    ) -> Result<(), Self::Error> {
        self.values.push(value.serialize(ValueSerializer)?);
        Ok(())
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::list(self.values))
    }
}

impl ::serde::ser::SerializeTupleVariant for ValueSerializeTupleVariant {
    type Ok = ValueOwned;
    type Error = ValueError;

    fn serialize_field<T: ::serde::Serialize + ?Sized>(
        &mut self,
        value: &T,
    ) -> Result<(), Self::Error> {
        self.values.push(value.serialize(ValueSerializer)?);
        Ok(())
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::map([(
            KeyOwned::new(self.variant),
            ValueOwned::list(self.values),
        )]))
    }
}

impl ::serde::ser::SerializeMap for ValueSerializeMap {
    type Ok = ValueOwned;
    type Error = ValueError;

    fn serialize_key<T: ::serde::Serialize + ?Sized>(
        &mut self,
        key: &T,
    ) -> Result<(), Self::Error> {
        let key = match key.serialize(ValueSerializer)?.0 {
            ValueOwnedState::Str(s) => KeyOwned(s),
            other => KeyOwned::new(ValueOwned(other).view().to_string()),
        };
        self.key = Some(key);
        Ok(())
    }

    fn serialize_value<T: ::serde::Serialize + ?Sized>(
        &mut self,
        value: &T,
    ) -> Result<(), Self::Error> {
        let key = self
            .key
            .take()
            .ok_or_else(|| ::serde::ser::Error::custom("missing map key"))?;
        self.entries.push((key, value.serialize(ValueSerializer)?));
        Ok(())
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::map(self.entries))
    }
}

impl ::serde::ser::SerializeStruct for ValueSerializeStruct {
    type Ok = ValueOwned;
    type Error = ValueError;

    fn serialize_field<T: ::serde::Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        self.entries
            .push((KeyOwned::new(key), value.serialize(ValueSerializer)?));
        Ok(())
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::map(self.entries))
    }
}

impl ::serde::ser::SerializeStructVariant for ValueSerializeStructVariant {
    type Ok = ValueOwned;
    type Error = ValueError;

    fn serialize_field<T: ::serde::Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        self.entries
            .push((KeyOwned::new(key), value.serialize(ValueSerializer)?));
        Ok(())
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        Ok(ValueOwned::map([(
            KeyOwned::new(self.variant),
            ValueOwned::map(self.entries),
        )]))
    }
}
