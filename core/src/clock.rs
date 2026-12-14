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

//! Timestamp sources for native logging macros.

use alloc::boxed::Box;
use alloc::sync::Arc;
use core::fmt;

use crate::record::Timestamp;

/// A source of timestamps for log records.
pub trait Clock: fmt::Debug + Send + Sync + 'static {
    /// Returns the current timestamp.
    fn now(&self) -> Timestamp;
}

impl<T: Clock + ?Sized> Clock for Box<T> {
    fn now(&self) -> Timestamp {
        (**self).now()
    }
}

impl<T: Clock + ?Sized> Clock for Arc<T> {
    fn now(&self) -> Timestamp {
        (**self).now()
    }
}

impl<T: Clock + ?Sized> Clock for &'static T {
    fn now(&self) -> Timestamp {
        (**self).now()
    }
}

/// A clock that always returns the Unix epoch.
#[derive(Debug, Default, Clone)]
#[non_exhaustive]
pub struct ZeroClock {}

impl ZeroClock {
    /// Creates a new [`ZeroClock`].
    pub const fn new() -> Self {
        Self {}
    }
}

impl Clock for ZeroClock {
    fn now(&self) -> Timestamp {
        Timestamp::UNIX_EPOCH
    }
}

/// A clock that reads the system time.
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
#[derive(Debug, Default, Clone)]
#[non_exhaustive]
pub struct SystemClock {}

#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
impl SystemClock {
    /// Creates a new [`SystemClock`].
    pub const fn new() -> Self {
        Self {}
    }
}

#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        Timestamp::now()
    }
}
