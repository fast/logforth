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

use crate::diagnostic::Diagnostic;
use crate::error::Error;
use crate::kv::KeyOwned;
use crate::kv::ValueOwned;
use crate::kv::Visitor;

/// A static diagnostic context of key-value pairs.
///
/// Entries are visited in insertion order; inserting an existing key replaces its value in place,
/// and removing a key preserves the relative order of remaining entries.
///
/// # Examples
///
/// ```
/// use logforth_core::diagnostic::StaticDiagnostic;
///
/// let mut diagnostic = StaticDiagnostic::default();
/// diagnostic.insert("app_name", "acme");
/// diagnostic.insert("workers", 4);
/// ```
#[derive(Default, Debug, Clone)]
#[non_exhaustive]
pub struct StaticDiagnostic {
    kvs: Vec<(KeyOwned, ValueOwned)>,
}

impl StaticDiagnostic {
    /// Creates a new [`StaticDiagnostic`] populated from `kvs`.
    pub fn new<K, V, I>(kvs: I) -> Self
    where
        K: Into<KeyOwned>,
        V: Into<ValueOwned>,
        I: IntoIterator<Item = (K, V)>,
    {
        let iter = kvs.into_iter();
        let mut diagnostic = Self {
            kvs: Vec::with_capacity(iter.size_hint().0),
        };
        for (key, value) in iter {
            diagnostic.insert(key, value);
        }
        diagnostic
    }

    /// Returns whether the context contains no fields.
    pub fn is_empty(&self) -> bool {
        self.kvs.is_empty()
    }

    /// Returns the number of distinct keys in the context.
    pub fn len(&self) -> usize {
        self.kvs.len()
    }

    /// Inserts a key-value pair, returning the previous value if the key was already present.
    pub fn insert<K, V>(&mut self, key: K, value: V) -> Option<ValueOwned>
    where
        K: Into<KeyOwned>,
        V: Into<ValueOwned>,
    {
        let key = key.into();
        let value = value.into();
        for (existing, current) in &mut self.kvs {
            if *existing == key {
                return Some(std::mem::replace(current, value));
            }
        }
        self.kvs.push((key, value));
        None
    }

    /// Removes a key-value pair, returning the removed value if the key was present.
    pub fn remove(&mut self, key: &str) -> Option<ValueOwned> {
        let index = self
            .kvs
            .iter()
            .position(|(existing, _)| existing.as_str() == key)?;
        Some(self.kvs.remove(index).1)
    }
}

impl Diagnostic for StaticDiagnostic {
    fn visit(&self, visitor: &mut dyn Visitor) -> Result<(), Error> {
        for (key, value) in &self.kvs {
            visitor.visit(key.view(), value.view())?;
        }
        Ok(())
    }
}
