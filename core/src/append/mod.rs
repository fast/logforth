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

//! Appenders and combinators that deliver log records to output targets.
//!
//! [`Append`] receives structured [`Record`] metadata, message, and [`Context`] directly so
//! protocol-native appenders can encode typed fields without intermediate text serialization, while
//! byte-stream appenders compose a [`Layout`](crate::layout::Layout) internally and own record
//! framing (such as a trailing newline).
//!
//! `Box<T>`, `Arc<T>`, and `&'static T` forward [`Append`]. The latter two let pipelines share a
//! stateful appender. Wrap an appender in [`Filtered`] to select records or [`WithContext`] to add
//! context.

use alloc::boxed::Box;
use alloc::sync::Arc;
use core::fmt;

use crate::context::Context;
use crate::error::Error;
use crate::record::LevelMask;
use crate::record::Record;

mod filtered;
pub use self::filtered::Filtered;

#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
mod stdio;
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub use self::stdio::Stderr;
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub use self::stdio::Stdout;

#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
mod testing;
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub use self::testing::Testing;

mod with_context;
pub use self::with_context::WithContext;

/// An appender that processes and delivers log records.
///
/// Implementations must remain thread-safe (`Send + Sync`) and must never route log records back
/// into their owning [`Logger`](crate::Logger).
pub trait Append: fmt::Debug + Send + Sync + 'static {
    /// Returns the levels this appender may process.
    ///
    /// Pipelines cache this mask during configuration and skip records at excluded levels.
    fn level_mask(&self) -> LevelMask {
        LevelMask::ALL
    }

    /// Delivers `record` and its associated context `ctx` to the target appender.
    ///
    /// # Errors
    ///
    /// Returns an [`Error`] if formatting, encoding, or writing the record fails.
    fn append(&self, record: &Record, ctx: &dyn Context) -> Result<(), Error>;
}

impl<T: Append + ?Sized> Append for Box<T> {
    fn level_mask(&self) -> LevelMask {
        (**self).level_mask()
    }

    fn append(&self, record: &Record, ctx: &dyn Context) -> Result<(), Error> {
        (**self).append(record, ctx)
    }
}

impl<T: Append + ?Sized> Append for Arc<T> {
    fn level_mask(&self) -> LevelMask {
        (**self).level_mask()
    }

    fn append(&self, record: &Record, ctx: &dyn Context) -> Result<(), Error> {
        (**self).append(record, ctx)
    }
}

impl<T: Append + ?Sized> Append for &'static T {
    fn level_mask(&self) -> LevelMask {
        (**self).level_mask()
    }

    fn append(&self, record: &Record, ctx: &dyn Context) -> Result<(), Error> {
        (**self).append(record, ctx)
    }
}
