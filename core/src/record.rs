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

//! Structured log records and severity levels.
//!
//! Synchronous logging paths construct a borrowed [`Record`] via `RecordBuilder::now`,
//! [`RecordBuilder::new`], or the native logging macros. Asynchronous boundaries promote a
//! [`Record`] into a `'static + Send + Sync` [`RecordOwned`] via [`Record::to_owned`] and borrow it
//! back through [`RecordOwned::with`].

use alloc::borrow::Cow;
use alloc::format;
use alloc::string::ToString;
use alloc::vec::Vec;
use core::fmt;
use core::ops;
use core::str::FromStr;
use core::time::Duration;
#[cfg(feature = "std")]
use std::time::SystemTime;

use crate::error::Error;
use crate::kv;
use crate::kv::KeyValues;
use crate::str::RefStr;

/// Signed nanoseconds relative to the Unix epoch (1970-01-01T00:00:00Z).
///
/// # Examples
///
/// ```
/// use core::time::Duration;
///
/// use logforth_core::record::Timestamp;
///
/// let time = Timestamp::UNIX_EPOCH
///     .checked_sub(Duration::from_nanos(1))
///     .unwrap();
/// assert_eq!(time.as_secs(), -1);
/// assert_eq!(time.subsec_nanos(), 999_999_999);
/// ```
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Timestamp {
    nanos: i128,
}

impl Timestamp {
    /// The Unix epoch (1970-01-01T00:00:00Z).
    pub const UNIX_EPOCH: Self = Self { nanos: 0 };

    /// Creates a timestamp from signed nanoseconds since the Unix epoch.
    pub const fn from_nanos(nanos: i128) -> Self {
        Self { nanos }
    }

    /// Creates a timestamp from signed seconds since the Unix epoch.
    pub const fn from_secs(secs: i64) -> Self {
        Self {
            nanos: (secs as i128) * 1_000_000_000,
        }
    }

    /// Returns signed nanoseconds since the Unix epoch.
    pub const fn as_nanos(self) -> i128 {
        self.nanos
    }

    /// Returns seconds since the Unix epoch, rounded toward negative infinity.
    pub const fn as_secs(self) -> i128 {
        self.nanos.div_euclid(1_000_000_000)
    }

    /// Returns the nonnegative nanosecond offset within the second.
    pub const fn subsec_nanos(self) -> u32 {
        self.nanos.rem_euclid(1_000_000_000) as u32
    }

    /// Adds a duration, returning `None` on overflow.
    pub const fn checked_add(self, duration: Duration) -> Option<Self> {
        match self.nanos.checked_add(duration.as_nanos() as i128) {
            Some(nanos) => Some(Self { nanos }),
            None => None,
        }
    }

    /// Subtracts a duration, returning `None` on overflow.
    pub const fn checked_sub(self, duration: Duration) -> Option<Self> {
        match self.nanos.checked_sub(duration.as_nanos() as i128) {
            Some(nanos) => Some(Self { nanos }),
            None => None,
        }
    }

    /// Reads the system time, falling back to the Unix epoch on overflow or on
    /// `wasm32-unknown-unknown`.
    #[cfg(feature = "std")]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn now() -> Self {
        #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
        {
            Self::UNIX_EPOCH
        }
        #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
        {
            Self::try_from(SystemTime::now()).unwrap_or(Self::UNIX_EPOCH)
        }
    }
}

#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
impl TryFrom<SystemTime> for Timestamp {
    type Error = Error;

    fn try_from(time: SystemTime) -> Result<Self, Error> {
        match time.duration_since(SystemTime::UNIX_EPOCH) {
            Ok(duration) => Self::UNIX_EPOCH.checked_add(duration),
            Err(err) => Self::UNIX_EPOCH.checked_sub(err.duration()),
        }
        .ok_or_else(|| Error::new("system time out of timestamp range"))
    }
}

#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
impl TryFrom<Timestamp> for SystemTime {
    type Error = Error;

    fn try_from(time: Timestamp) -> Result<Self, Error> {
        let out_of_range = || Error::new("timestamp out of system time range");
        let nanos = time.nanos.unsigned_abs();
        let secs = u64::try_from(nanos / 1_000_000_000).map_err(|_| out_of_range())?;
        let duration = Duration::new(secs, (nanos % 1_000_000_000) as u32);
        if time.nanos < 0 {
            Self::UNIX_EPOCH.checked_sub(duration)
        } else {
            Self::UNIX_EPOCH.checked_add(duration)
        }
        .ok_or_else(out_of_range)
    }
}

/// A borrowed log event carrying timestamp, severity, source location, an optional formatted
/// message, and structured key-values.
#[derive(Clone, Debug)]
pub struct Record<'a> {
    // the event timestamp
    time: Timestamp,

    // the metadata
    level: Level,
    module_path: Option<RefStr<'a>>,
    file: Option<RefStr<'a>>,
    line: Option<u32>,
    column: Option<u32>,

    // the message
    message: Option<fmt::Arguments<'a>>,

    // structural logging
    kvs: KeyValues<'a>,
}

impl<'a> Record<'a> {
    /// Returns the timestamp captured by `RecordBuilder::now` or supplied through
    /// [`RecordBuilder::new`] or [`RecordBuilder::time`].
    pub const fn time(&self) -> Timestamp {
        self.time
    }

    /// Returns the severity [`Level`] of the record.
    pub const fn level(&self) -> Level {
        self.level
    }

    /// Returns the module path used for routing, if set. Native macros populate the Rust module
    /// path; bridges may map a logical routing path here.
    pub const fn module_path(&self) -> Option<&'a str> {
        match self.module_path {
            Some(s) => Some(s.get()),
            None => None,
        }
    }

    /// Returns the module path if it was supplied with `'static` provenance.
    pub const fn module_path_static(&self) -> Option<&'static str> {
        match self.module_path {
            Some(s) => s.get_static(),
            None => None,
        }
    }

    /// Returns the source file path where the record was emitted, if set.
    pub const fn file(&self) -> Option<&'a str> {
        match self.file {
            Some(s) => Some(s.get()),
            None => None,
        }
    }

    /// Returns the source file path if it was supplied with `'static` provenance.
    pub const fn file_static(&self) -> Option<&'static str> {
        match self.file {
            Some(s) => s.get_static(),
            None => None,
        }
    }

    /// Returns the terminal filename component of [`Record::file`], if present.
    pub fn filename(&self) -> Option<&'a str> {
        let mut parts = self
            .file()?
            .rsplit(['/', '\\'])
            .skip_while(|s| s.is_empty() || *s == ".");
        let last = parts.next()?;
        if last == ".." { None } else { Some(last) }
    }

    /// Returns the 1-based source line number where the record was emitted, if set.
    pub const fn line(&self) -> Option<u32> {
        self.line
    }

    /// Returns the 1-based source column number where the record was emitted, if set.
    pub const fn column(&self) -> Option<u32> {
        self.column
    }

    /// Returns the format arguments for the optional message.
    pub const fn message(&self) -> Option<fmt::Arguments<'a>> {
        self.message
    }

    /// Returns the message body if present and available as a static string.
    pub const fn message_static(&self) -> Option<&'static str> {
        match self.message {
            Some(message) => message.as_str(),
            None => None,
        }
    }

    /// Returns the structured key-value pairs attached to this record.
    pub const fn key_values(&self) -> KeyValues<'a> {
        self.kvs
    }

    /// Creates a [`RecordBuilder`] initialized with a copy of this record's fields.
    pub const fn to_builder(&self) -> RecordBuilder<'a> {
        RecordBuilder {
            record: Record {
                time: self.time,
                level: self.level,
                module_path: self.module_path,
                file: self.file,
                line: self.line,
                column: self.column,
                message: self.message,
                kvs: self.kvs,
            },
        }
    }

    /// Converts this borrowed record into a `'static` [`RecordOwned`] snapshot.
    ///
    /// Fields backed by `'static` strings preserve their static borrows without heap allocation,
    /// while formatted messages and borrowed values are materialized.
    pub fn to_owned(&self) -> RecordOwned {
        RecordOwned {
            time: self.time,
            level: self.level,
            module_path: self.module_path.map(|m| m.into_cow_static()),
            file: self.file.map(|f| f.into_cow_static()),
            line: self.line,
            column: self.column,
            message: self.message.map(|message| match message.as_str() {
                Some(s) => Cow::Borrowed(s),
                None => Cow::Owned(message.to_string()),
            }),
            kvs: self
                .kvs
                .iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
        }
    }
}

/// A builder for constructing a [`Record`].
///
/// Start with [`RecordBuilder::new`] for a supplied timestamp or, with `std`,
/// `RecordBuilder::now` for the current time. Both default to [`Level::Info`] with no source
/// location, message, or application key-values.
#[derive(Debug)]
pub struct RecordBuilder<'a> {
    record: Record<'a>,
}

impl<'a> RecordBuilder<'a> {
    /// Creates a builder with the supplied timestamp without reading the system clock.
    pub const fn new(time: Timestamp) -> Self {
        RecordBuilder {
            record: Record {
                time,
                level: Level::Info,
                module_path: None,
                file: None,
                line: None,
                column: None,
                message: None,
                kvs: KeyValues::empty(),
            },
        }
    }

    /// Creates a builder with the current system time.
    #[cfg(feature = "std")]
    #[cfg_attr(docsrs, doc(cfg(feature = "std")))]
    pub fn now() -> Self {
        Self::new(Timestamp::now())
    }

    /// Sets [`Record::time`].
    pub const fn time(mut self, time: Timestamp) -> Self {
        self.record.time = time;
        self
    }

    /// Sets [`Record::message`] from format arguments or clears it with `None`.
    pub fn message(mut self, message: impl Into<Option<fmt::Arguments<'a>>>) -> Self {
        self.record.message = message.into();
        self
    }

    /// Sets [`Record::level`].
    pub const fn level(mut self, level: Level) -> Self {
        self.record.level = level;
        self
    }

    /// Sets [`Record::module_path`] from an optional borrowed string.
    pub const fn module_path(mut self, path: Option<&'a str>) -> Self {
        self.record.module_path = match path {
            Some(path) => Some(RefStr::Borrowed(path)),
            None => None,
        };
        self
    }

    /// Sets [`Record::module_path`] from a `'static` string literal, preserving static provenance.
    pub const fn module_path_static(mut self, path: &'static str) -> Self {
        self.record.module_path = Some(RefStr::Static(path));
        self
    }

    /// Sets [`Record::file`] from an optional borrowed string.
    pub const fn file(mut self, file: Option<&'a str>) -> Self {
        self.record.file = match file {
            Some(file) => Some(RefStr::Borrowed(file)),
            None => None,
        };
        self
    }

    /// Sets [`Record::file`] from a `'static` string literal, preserving static provenance.
    pub const fn file_static(mut self, file: &'static str) -> Self {
        self.record.file = Some(RefStr::Static(file));
        self
    }

    /// Sets [`Record::line`].
    pub const fn line(mut self, line: Option<u32>) -> Self {
        self.record.line = line;
        self
    }

    /// Sets [`Record::column`].
    pub const fn column(mut self, column: Option<u32>) -> Self {
        self.record.column = column;
        self
    }

    /// Sets [`Record::key_values`].
    pub fn key_values(mut self, kvs: impl Into<KeyValues<'a>>) -> Self {
        self.record.kvs = kvs.into();
        self
    }

    /// Consumes the builder and returns the constructed [`Record`].
    pub const fn build(self) -> Record<'a> {
        self.record
    }
}

/// An owned `'static` snapshot of a [`Record`] suitable for sending across threads or channels.
#[derive(Clone, Debug)]
pub struct RecordOwned {
    // the event timestamp
    time: Timestamp,

    // the metadata
    level: Level,
    module_path: Option<Cow<'static, str>>,
    file: Option<Cow<'static, str>>,
    line: Option<u32>,
    column: Option<u32>,

    // the message
    message: Option<Cow<'static, str>>,

    // structural logging
    kvs: Vec<(kv::KeyOwned, kv::ValueOwned)>,
}

impl RecordOwned {
    /// Invokes `f` with a borrowed [`Record`] view over this owned snapshot and returns its
    /// result.
    pub fn with<R>(&self, f: impl FnOnce(Record<'_>) -> R) -> R {
        let mut record = Record {
            time: self.time,
            level: self.level,
            module_path: self.module_path.as_ref().map(RefStr::from),
            file: self.file.as_ref().map(RefStr::from),
            line: self.line,
            column: self.column,
            message: None,
            kvs: KeyValues::from(self.kvs.as_slice()),
        };
        match &self.message {
            Some(message) => {
                let args = format_args!("{message}");
                record.message = Some(args);
                f(record)
            }
            None => f(record),
        }
    }
}

/// The importance or severity of a log event.
///
/// Higher discriminants represent more severe events (`Trace = 1` through `Fatal4 = 24`).
/// [`FromStr`] parses ASCII case-insensitive level names (`"trace"` through `"fatal4"`).
///
/// The 24 variants follow the [OpenTelemetry severity number specification][severity-number] and
/// [mapping guideline][mapping-guideline].
///
/// [severity-number]: https://opentelemetry.io/docs/specs/otel/logs/data-model/#field-severitynumber
/// [mapping-guideline]: https://opentelemetry.io/docs/specs/otel/logs/data-model-appendix/#appendix-b-severitynumber-example-mappings
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum Level {
    /// TRACE. A fine-grained debugging event.
    ///
    /// Typically disabled in default configurations.
    Trace = 1,
    /// TRACE2. A fine-grained debugging event.
    ///
    /// Typically disabled in default configurations.
    Trace2 = 2,
    /// TRACE3. A fine-grained debugging event.
    ///
    /// Typically disabled in default configurations.
    Trace3 = 3,
    /// TRACE4. A fine-grained debugging event.
    ///
    /// Typically disabled in default configurations.
    Trace4 = 4,
    /// DEBUG. A debugging event.
    Debug = 5,
    /// DEBUG2. A debugging event.
    Debug2 = 6,
    /// DEBUG3. A debugging event.
    Debug3 = 7,
    /// DEBUG4. A debugging event.
    Debug4 = 8,
    /// INFO. An informational event.
    ///
    /// Indicates that an event happened.
    Info = 9,
    /// INFO2. An informational event.
    ///
    /// Indicates that an event happened.
    Info2 = 10,
    /// INFO3. An informational event.
    ///
    /// Indicates that an event happened.
    Info3 = 11,
    /// INFO4. An informational event.
    ///
    /// Indicates that an event happened.
    Info4 = 12,
    /// WARN. A warning event.
    ///
    /// Not an error but is likely more important than an informational event.
    Warn = 13,
    /// WARN2. A warning event.
    ///
    /// Not an error but is likely more important than an informational event.
    Warn2 = 14,
    /// WARN3. A warning event.
    ///
    /// Not an error but is likely more important than an informational event.
    Warn3 = 15,
    /// WARN4. A warning event.
    ///
    /// Not an error but is likely more important than an informational event.
    Warn4 = 16,
    /// ERROR. An error event.
    ///
    /// Something went wrong.
    Error = 17,
    /// ERROR2. An error event.
    ///
    /// Something went wrong.
    Error2 = 18,
    /// ERROR3. An error event.
    ///
    /// Something went wrong.
    Error3 = 19,
    /// ERROR4. An error event.
    ///
    /// Something went wrong.
    Error4 = 20,
    /// FATAL. A fatal error such as application or system crash.
    Fatal = 21,
    /// FATAL2. A fatal error such as application or system crash.
    Fatal2 = 22,
    /// FATAL3. A fatal error such as application or system crash.
    Fatal3 = 23,
    /// FATAL4. A fatal error such as application or system crash.
    Fatal4 = 24,
}

impl Level {
    /// All 24 severity levels in ascending severity order from [`Level::Trace`] to
    /// [`Level::Fatal4`].
    pub const ALL: [Level; 24] = [
        Level::Trace,
        Level::Trace2,
        Level::Trace3,
        Level::Trace4,
        Level::Debug,
        Level::Debug2,
        Level::Debug3,
        Level::Debug4,
        Level::Info,
        Level::Info2,
        Level::Info3,
        Level::Info4,
        Level::Warn,
        Level::Warn2,
        Level::Warn3,
        Level::Warn4,
        Level::Error,
        Level::Error2,
        Level::Error3,
        Level::Error4,
        Level::Fatal,
        Level::Fatal2,
        Level::Fatal3,
        Level::Fatal4,
    ];

    /// Returns the uppercase canonical name of this `Level` (matching its [`fmt::Display`] output).
    pub const fn name(&self) -> &'static str {
        const LEVEL_NAMES: [&str; 24] = [
            "TRACE", "TRACE2", "TRACE3", "TRACE4", "DEBUG", "DEBUG2", "DEBUG3", "DEBUG4", "INFO",
            "INFO2", "INFO3", "INFO4", "WARN", "WARN2", "WARN3", "WARN4", "ERROR", "ERROR2",
            "ERROR3", "ERROR4", "FATAL", "FATAL2", "FATAL3", "FATAL4",
        ];
        LEVEL_NAMES[*self as usize - 1]
    }
}

impl fmt::Debug for Level {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.name())
    }
}

impl fmt::Display for Level {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.name())
    }
}

impl FromStr for Level {
    type Err = Error;
    fn from_str(s: &str) -> Result<Level, Self::Err> {
        for level in Level::ALL {
            if s.eq_ignore_ascii_case(level.name()) {
                return Ok(level);
            }
        }

        Err(Error::new(format!("unknown log level {s:?}")))
    }
}

/// A set of severity levels, empty by default.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct LevelMask(u32);

impl LevelMask {
    /// The empty set of levels.
    pub const EMPTY: Self = Self(0);

    /// The set of all 24 levels.
    pub const ALL: Self = Self((1u32 << 24) - 1);

    /// Creates a mask containing only `level`.
    pub const fn from_level(level: Level) -> Self {
        Self(1u32 << (level as u8 - 1))
    }

    /// Returns whether the mask contains `level`.
    pub const fn contains(self, level: Level) -> bool {
        (self.0 & (1u32 << (level as u8 - 1))) != 0
    }

    /// Returns whether the mask contains no levels.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns the levels present in either mask.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns the levels present in both masks.
    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// Returns the mask with `level` included.
    pub const fn with(self, level: Level) -> Self {
        self.union(Self::from_level(level))
    }

    pub(crate) const fn from_bits(bits: u32) -> Self {
        Self(bits & Self::ALL.0)
    }

    pub(crate) const fn bits(self) -> u32 {
        self.0
    }
}

impl ops::BitOr for LevelMask {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        self.union(rhs)
    }
}

impl ops::BitOrAssign for LevelMask {
    fn bitor_assign(&mut self, rhs: Self) {
        *self = self.union(rhs);
    }
}

impl ops::BitAnd for LevelMask {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self {
        self.intersection(rhs)
    }
}

impl ops::BitAndAssign for LevelMask {
    fn bitand_assign(&mut self, rhs: Self) {
        *self = self.intersection(rhs);
    }
}

impl fmt::Debug for LevelMask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set()
            .entries(Level::ALL.into_iter().filter(|level| self.contains(*level)))
            .finish()
    }
}
