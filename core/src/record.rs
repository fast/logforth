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
//! Synchronous logging paths construct a borrowed [`Record`] via [`RecordBuilder::now`],
//! [`RecordBuilder::new`], or the native logging macros. Asynchronous boundaries promote a
//! [`Record`] into a `'static + Send + Sync` [`RecordOwned`] via [`Record::to_owned`] and borrow it
//! back through [`RecordOwned::as_record`].

use std::borrow::Cow;
use std::fmt;
use std::ops;
use std::str::FromStr;
use std::time::SystemTime;

use crate::error::Error;
use crate::kv;
use crate::kv::Fields;
use crate::str::RefStr;

/// The text of a log event, supplied directly or through deferred format arguments.
///
/// [`as_str`][Self::as_str] borrows available text without formatting. Use
/// [`Display`][fmt::Display] to write any message or [`to_cow`][Self::to_cow] to retain its text
/// beyond the record.
///
/// # Examples
///
/// ```
/// use logforth_core::record::Message;
/// use logforth_core::record::RecordBuilder;
///
/// let status = 202;
/// let args = format_args!("accepted {status}");
/// let record = RecordBuilder::now().message(args).build();
/// let snapshot = record.to_owned();
/// let message = snapshot.as_record().message().unwrap();
/// assert_eq!(message.as_str(), Some("accepted 202"));
///
/// let ready = RecordBuilder::now()
///     .message(Message::static_str("ready"))
///     .build();
/// assert_eq!(ready.to_owned().as_record().message_static(), Some("ready"));
/// ```
#[derive(Clone, Copy)]
pub struct Message<'a>(MessageState<'a>);

#[derive(Clone, Copy)]
enum MessageState<'a> {
    Str(RefStr<'a>),
    Arguments(fmt::Arguments<'a>),
}

impl<'a> Message<'a> {
    /// Borrows text for the lifetime of the record.
    pub const fn str(s: &'a str) -> Self {
        Self(MessageState::Str(RefStr::Borrowed(s)))
    }

    /// Borrows text that an owned snapshot can retain without copying.
    pub const fn static_str(s: &'static str) -> Self {
        Self(MessageState::Str(RefStr::Static(s)))
    }

    /// Returns the text if available without formatting.
    ///
    /// For format arguments this follows [`fmt::Arguments::as_str`]. Messages borrowed
    /// from a [`RecordOwned`] always have text, including an explicitly empty message.
    pub const fn as_str(&self) -> Option<&'a str> {
        match self.0 {
            MessageState::Str(s) => Some(s.as_str()),
            MessageState::Arguments(s) => s.as_str(),
        }
    }

    /// Returns the text if the message retains a static borrow.
    pub const fn to_static_str(self) -> Option<&'static str> {
        match self.0 {
            MessageState::Str(s) => s.to_static_str(),
            MessageState::Arguments(s) => s.as_str(),
        }
    }

    /// Borrows static text, copies other text, or renders deferred arguments.
    #[inline]
    pub fn to_cow(self) -> Cow<'static, str> {
        match self.0 {
            MessageState::Str(s) => s.to_cow(),
            MessageState::Arguments(args) => match args.as_str() {
                Some(s) => Cow::Borrowed(s),
                None => Cow::Owned(args.to_string()),
            },
        }
    }
}

impl<'a> From<&'a str> for Message<'a> {
    fn from(s: &'a str) -> Self {
        Self::str(s)
    }
}

impl<'a> From<fmt::Arguments<'a>> for Message<'a> {
    fn from(args: fmt::Arguments<'a>) -> Self {
        match args.as_str() {
            Some(s) => Self::static_str(s),
            None => Self(MessageState::Arguments(args)),
        }
    }
}

impl fmt::Display for Message<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            MessageState::Str(s) => f.write_str(s.as_str()),
            MessageState::Arguments(args) => f.write_fmt(args),
        }
    }
}

impl fmt::Debug for Message<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for Message<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.as_str() {
            Some(s) => serializer.serialize_str(s),
            None => serializer.collect_str(self),
        }
    }
}

/// A borrowed log event carrying timestamp, severity, source location, an optional
/// message, and structured attributes.
#[derive(Clone, Debug)]
pub struct Record<'a> {
    // the event timestamp
    time: SystemTime,

    // the metadata
    level: Level,
    module_path: Option<RefStr<'a>>,
    file: Option<RefStr<'a>>,
    line: Option<u32>,
    column: Option<u32>,

    message: Option<Message<'a>>,
    attributes: Fields<'a>,
}

impl<'a> Record<'a> {
    /// Returns the timestamp captured by [`RecordBuilder::now`] or supplied through
    /// [`RecordBuilder::new`] or [`RecordBuilder::time`].
    pub const fn time(&self) -> SystemTime {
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
            Some(s) => Some(s.as_str()),
            None => None,
        }
    }

    /// Returns the module path if it was supplied with `'static` provenance.
    pub const fn module_path_static(&self) -> Option<&'static str> {
        match self.module_path {
            Some(s) => s.to_static_str(),
            None => None,
        }
    }

    /// Returns the source file path where the record was emitted, if set.
    pub const fn file(&self) -> Option<&'a str> {
        match self.file {
            Some(s) => Some(s.as_str()),
            None => None,
        }
    }

    /// Returns the source file path if it was supplied with `'static` provenance.
    pub const fn file_static(&self) -> Option<&'static str> {
        match self.file {
            Some(s) => s.to_static_str(),
            None => None,
        }
    }

    /// Returns the terminal filename component of [`Record::file`], if present.
    pub fn filename(&self) -> Option<&'a str> {
        self.file()
            .map(std::path::Path::new)
            .and_then(std::path::Path::file_name)
            .and_then(std::ffi::OsStr::to_str)
    }

    /// Returns the 1-based source line number where the record was emitted, if set.
    pub const fn line(&self) -> Option<u32> {
        self.line
    }

    /// Returns the 1-based source column number where the record was emitted, if set.
    pub const fn column(&self) -> Option<u32> {
        self.column
    }

    /// Returns the optional message. An empty message is distinct from an absent one.
    pub const fn message(&self) -> Option<Message<'a>> {
        self.message
    }

    /// Returns the message body if present and available as a static string.
    pub const fn message_static(&self) -> Option<&'static str> {
        match self.message {
            Some(message) => message.to_static_str(),
            None => None,
        }
    }

    /// Returns the fields attached to this record, separate from the logger's
    /// [context][crate::context::Context].
    pub const fn attributes(&self) -> Fields<'a> {
        self.attributes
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
                attributes: self.attributes,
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
            module_path: self.module_path.map(RefStr::to_cow),
            file: self.file.map(RefStr::to_cow),
            line: self.line,
            column: self.column,
            message: self.message.map(Message::to_cow),
            attributes: self
                .attributes
                .iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
        }
    }
}

/// A builder for constructing a [`Record`].
///
/// Start with [`RecordBuilder::now`] for the current time or [`RecordBuilder::new`] for
/// a supplied timestamp. Both default to [`Level::Info`] with no source location, message,
/// or attributes.
#[derive(Debug)]
pub struct RecordBuilder<'a> {
    record: Record<'a>,
}

impl<'a> RecordBuilder<'a> {
    /// Creates a builder with the supplied timestamp without reading the system clock.
    pub const fn new(time: SystemTime) -> Self {
        RecordBuilder {
            record: Record {
                time,
                level: Level::Info,
                module_path: None,
                file: None,
                line: None,
                column: None,
                message: None,
                attributes: Fields::empty(),
            },
        }
    }

    /// Creates a builder with the current system time.
    pub fn now() -> Self {
        Self::new(SystemTime::now())
    }

    /// Sets [`Record::time`].
    pub const fn time(mut self, time: SystemTime) -> Self {
        self.record.time = time;
        self
    }

    /// Sets [`Record::message`] from [`format_args!`], a borrowed `&str`, or a [`Message`].
    ///
    /// Passing `&str` borrows the text for this record. Use [`Message::static_str`] to
    /// preserve a static borrow across owned snapshots.
    pub fn message(self, message: impl Into<Message<'a>>) -> Self {
        self.optional_message(Some(message.into()))
    }

    /// Forwards an optional [`Record::message`] or clears it with `None`.
    pub const fn optional_message(mut self, message: Option<Message<'a>>) -> Self {
        self.record.message = message;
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

    /// Sets [`Record::attributes`].
    pub fn attributes(mut self, attributes: impl Into<Fields<'a>>) -> Self {
        self.record.attributes = attributes.into();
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
    time: SystemTime,

    // the metadata
    level: Level,
    module_path: Option<Cow<'static, str>>,
    file: Option<Cow<'static, str>>,
    line: Option<u32>,
    column: Option<u32>,

    message: Option<Cow<'static, str>>,
    attributes: Vec<(kv::KeyOwned, kv::ValueOwned)>,
}

impl RecordOwned {
    /// Borrows this snapshot as a [`Record`] without allocating or formatting.
    ///
    /// Each present message has text available through [`Message::as_str`]. Static strings
    /// keep their original lifetime and other strings borrow from this snapshot.
    pub fn as_record(&self) -> Record<'_> {
        Record {
            time: self.time,
            level: self.level,
            module_path: self.module_path.as_ref().map(RefStr::from),
            file: self.file.as_ref().map(RefStr::from),
            line: self.line,
            column: self.column,
            message: self
                .message
                .as_ref()
                .map(|s| Message(MessageState::Str(RefStr::from(s)))),
            attributes: Fields::from(&self.attributes),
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
