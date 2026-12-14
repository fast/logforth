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

//! Time sources for log records.

use std::fmt;
use std::sync::Arc;
use std::time::SystemTime;

/// A time source for constructing log records.
///
/// Native macros and `LogBridge` sample [`Logger::clock`][crate::Logger::clock] once per
/// record after the level check.
pub trait Clock: fmt::Debug + Send + Sync + 'static {
    /// Returns the current time.
    fn now(&self) -> SystemTime;
}

impl<T: Clock + ?Sized> Clock for Box<T> {
    fn now(&self) -> SystemTime {
        (**self).now()
    }
}

impl<T: Clock + ?Sized> Clock for Arc<T> {
    fn now(&self) -> SystemTime {
        (**self).now()
    }
}

impl<T: Clock + ?Sized> Clock for &'static T {
    fn now(&self) -> SystemTime {
        (**self).now()
    }
}

/// The default clock, using the system time or [`SystemTime::UNIX_EPOCH`] on
/// `wasm32-unknown-unknown`.
#[derive(Default, Debug, Clone)]
#[non_exhaustive]
pub struct SystemClock {}

impl SystemClock {
    /// Creates a system clock.
    pub const fn new() -> Self {
        Self {}
    }
}

impl Clock for SystemClock {
    fn now(&self) -> SystemTime {
        default_now()
    }
}

pub(crate) fn default_now() -> SystemTime {
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    {
        SystemTime::UNIX_EPOCH
    }
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    {
        SystemTime::now()
    }
}
