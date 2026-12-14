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

use crate::context::Context;
use crate::error::Error;
use crate::kv::KeyOwned;
use crate::kv::ValueOwned;
use crate::kv::Visitor;

/// An owned context of key-value pairs.
///
/// Entries are stored as provided and visited in insertion order.
///
/// # Examples
///
/// ```
/// use logforth_core::context::ContextFields;
///
/// let fields = ContextFields::new([("app_name", "acme"), ("env", "prod")]);
/// ```
#[derive(Default, Debug, Clone)]
pub struct ContextFields {
    kvs: Vec<(KeyOwned, ValueOwned)>,
}

impl ContextFields {
    /// Creates a new [`ContextFields`] populated from `kvs`.
    pub fn new<K, V, I>(kvs: I) -> Self
    where
        K: Into<KeyOwned>,
        V: Into<ValueOwned>,
        I: IntoIterator<Item = (K, V)>,
    {
        Self {
            kvs: kvs.into_iter().map(|(k, v)| (k.into(), v.into())).collect(),
        }
    }

    /// Returns whether the context contains no fields.
    pub fn is_empty(&self) -> bool {
        self.kvs.is_empty()
    }

    /// Returns the number of entries in the context.
    pub fn len(&self) -> usize {
        self.kvs.len()
    }
}

impl Context for ContextFields {
    fn visit(&self, visitor: &mut dyn Visitor) -> Result<(), Error> {
        for (key, value) in &self.kvs {
            visitor.visit(key.view(), value.view())?;
        }
        Ok(())
    }
}
