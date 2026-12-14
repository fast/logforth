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
use crate::kv;

impl Context for () {
    fn visit(&self, _: &mut dyn kv::Visitor) -> Result<(), Error> {
        Ok(())
    }
}

impl<T: Context> Context for Option<T> {
    fn visit(&self, visitor: &mut dyn kv::Visitor) -> Result<(), Error> {
        if let Some(ctx) = self {
            ctx.visit(visitor)?;
        }
        Ok(())
    }
}

impl<T: Context> Context for [T] {
    fn visit(&self, visitor: &mut dyn kv::Visitor) -> Result<(), Error> {
        for ctx in self {
            ctx.visit(visitor)?;
        }
        Ok(())
    }
}

impl<T: Context, const N: usize> Context for [T; N] {
    fn visit(&self, visitor: &mut dyn kv::Visitor) -> Result<(), Error> {
        self.as_slice().visit(visitor)
    }
}

impl<T: Context> Context for Vec<T> {
    fn visit(&self, visitor: &mut dyn kv::Visitor) -> Result<(), Error> {
        self.as_slice().visit(visitor)
    }
}
