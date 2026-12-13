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
use std::io::Write as _;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

use crate::Facility;
use crate::Severity;

/// A failure to encode a syslog message or structured-data field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatError(FormatErrorKind);

impl FormatError {
    /// Returns the cause of the formatting failure.
    pub const fn kind(&self) -> FormatErrorKind {
        self.0
    }
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.0 {
            FormatErrorKind::TimestampOutOfRange => "timestamp outside the supported range",
            FormatErrorKind::InvalidSdId => "invalid structured-data ID",
            FormatErrorKind::DuplicateSdId => "duplicate structured-data ID",
            FormatErrorKind::InvalidSdParamName => "invalid structured-data parameter name",
            FormatErrorKind::InvalidMessage => "invalid message",
        })
    }
}

impl std::error::Error for FormatError {}

/// Causes of syslog formatting failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FormatErrorKind {
    /// The timestamp cannot be represented.
    TimestampOutOfRange,
    /// A structured-data ID is malformed or lacks an enterprise number.
    InvalidSdId,
    /// Two structured-data elements have the same ID.
    DuplicateSdId,
    /// A structured-data parameter name is malformed.
    InvalidSdParamName,
    /// The message body is malformed.
    InvalidMessage,
}

/// Reusable facility and header fields for syslog messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyslogHeader {
    facility: Facility,
    hostname: Option<String>,
    app_name: Option<String>,
    proc_id: Option<String>,
}

impl SyslogHeader {
    /// Creates a header with the user facility and all other fields empty.
    pub const fn empty() -> Self {
        Self {
            facility: Facility::User,
            hostname: None,
            app_name: None,
            proc_id: None,
        }
    }

    /// Reads the hostname, executable basename, and process ID.
    pub fn from_system() -> Self {
        let mut header = Self::empty().with_proc_id(std::process::id().to_string());
        if let Some(hostname) = system_hostname() {
            header = header.with_hostname(hostname);
        }
        if let Ok(path) = std::env::current_exe()
            && let Some(name) = path.file_name()
        {
            header = header.with_app_name(name.to_string_lossy());
        }
        header
    }

    /// Returns the facility used to encode message priorities.
    pub const fn facility(&self) -> Facility {
        self.facility
    }

    /// Sets the facility used to encode message priorities.
    pub const fn with_facility(mut self, facility: Facility) -> Self {
        self.facility = facility;
        self
    }

    /// Returns the host name.
    pub fn hostname(&self) -> Option<&str> {
        self.hostname.as_deref()
    }

    /// Sets the host name, keeping up to 255 non-space printable ASCII bytes.
    ///
    /// An empty result clears the field.
    pub fn with_hostname(mut self, hostname: impl AsRef<str>) -> Self {
        self.hostname = header_field(hostname.as_ref(), 255);
        self
    }

    /// Clears the host name.
    pub fn without_hostname(mut self) -> Self {
        self.hostname = None;
        self
    }

    /// Returns the application name.
    pub fn app_name(&self) -> Option<&str> {
        self.app_name.as_deref()
    }

    /// Sets the application name, keeping up to 48 non-space printable ASCII bytes.
    ///
    /// An empty result clears the field.
    pub fn with_app_name(mut self, app_name: impl AsRef<str>) -> Self {
        self.app_name = header_field(app_name.as_ref(), 48);
        self
    }

    /// Clears the application name.
    pub fn without_app_name(mut self) -> Self {
        self.app_name = None;
        self
    }

    /// Returns the process identifier.
    pub fn proc_id(&self) -> Option<&str> {
        self.proc_id.as_deref()
    }

    /// Sets the process identifier, keeping up to 128 non-space printable ASCII bytes.
    ///
    /// An empty result clears the field.
    pub fn with_proc_id(mut self, proc_id: impl AsRef<str>) -> Self {
        self.proc_id = header_field(proc_id.as_ref(), 128);
        self
    }

    /// Clears the process identifier.
    pub fn without_proc_id(mut self) -> Self {
        self.proc_id = None;
        self
    }
}

impl Default for SyslogHeader {
    fn default() -> Self {
        Self::from_system()
    }
}

fn header_bytes(value: &str, limit: usize) -> impl Iterator<Item = u8> + '_ {
    value.bytes().filter(u8::is_ascii_graphic).take(limit)
}

fn header_field(value: &str, limit: usize) -> Option<String> {
    let field: String = header_bytes(value, limit).map(char::from).collect();
    (!field.is_empty()).then_some(field)
}

fn valid_sd_name(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'=' | b']' | b'"'))
}

/// A named parameter of an RFC 5424 structured-data element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SdParam<'a> {
    name: &'a str,
    value: &'a str,
}

impl<'a> SdParam<'a> {
    /// Creates a parameter with an unescaped value.
    ///
    /// # Errors
    ///
    /// Returns an error if the name violates RFC 5424 PARAM-NAME syntax.
    pub fn new(name: &'a str, value: &'a str) -> Result<Self, FormatError> {
        if !valid_sd_name(name) {
            return Err(FormatError(FormatErrorKind::InvalidSdParamName));
        }
        Ok(Self { name, value })
    }

    /// Returns the parameter name.
    pub const fn name(&self) -> &'a str {
        self.name
    }

    /// Returns the unescaped parameter value.
    pub const fn value(&self) -> &'a str {
        self.value
    }
}

/// An RFC 5424 structured-data element with ordered parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SdElement<'a> {
    id: &'a str,
    params: &'a [SdParam<'a>],
}

impl<'a> SdElement<'a> {
    /// Creates an element with a standard or enterprise-qualified ID.
    ///
    /// # Errors
    ///
    /// Returns an error if the ID is malformed or unrecognized.
    pub fn new(id: &'a str, params: &'a [SdParam<'a>]) -> Result<Self, FormatError> {
        let qualified = id.split_once('@').is_some_and(|(name, number)| {
            !name.is_empty()
                && number.split('.').enumerate().all(|(index, part)| {
                    part.bytes().all(|b| b.is_ascii_digit())
                        && part
                            .parse::<u32>()
                            .is_ok_and(|value| index != 0 || (1..u32::MAX).contains(&value))
                })
        });
        let registered = matches!(
            id,
            "timeQuality"
                | "origin"
                | "meta"
                | "alarm"
                | "ssign"
                | "ssign-cert"
                | "snmp"
                | "PCNNode"
                | "PCNTerm"
        );
        if !valid_sd_name(id) || !(qualified || registered) {
            return Err(FormatError(FormatErrorKind::InvalidSdId));
        }
        Ok(Self { id, params })
    }

    /// Returns the structured-data ID.
    pub const fn id(&self) -> &'a str {
        self.id
    }

    /// Returns the parameters in wire order.
    pub const fn params(&self) -> &'a [SdParam<'a>] {
        self.params
    }
}

fn append_priority(buf: &mut Vec<u8>, header: &SyslogHeader, severity: Severity) {
    let priority = header.facility().priority(severity);
    buf.push(b'<');
    if priority >= 100 {
        buf.push(b'0' + priority / 100);
    }
    if priority >= 10 {
        buf.push(b'0' + priority / 10 % 10);
    }
    buf.extend_from_slice(&[b'0' + priority % 10, b'>']);
}

/// A fixed offset from UTC in seconds (`-86_399..=86_399`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct UtcOffset(i32);

impl UtcOffset {
    /// The zero offset.
    pub const UTC: Self = Self(0);

    /// Returns an offset for the given seconds east of UTC, or `None` outside the range.
    pub const fn from_seconds(seconds: i32) -> Option<Self> {
        if seconds >= -86_399 && seconds <= 86_399 {
            Some(Self(seconds))
        } else {
            None
        }
    }

    /// Returns the number of seconds east of UTC.
    pub const fn seconds(self) -> i32 {
        self.0
    }
}

struct CivilTime {
    year: i64,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
    second: u8,
    nanos: u32,
}

impl CivilTime {
    fn from_system_time(time: SystemTime, offset: UtcOffset) -> Result<Self, FormatError> {
        let out_of_range = || FormatError(FormatErrorKind::TimestampOutOfRange);
        let (unix_secs, nanos) = match time.duration_since(UNIX_EPOCH) {
            Ok(d) => (i128::from(d.as_secs()), d.subsec_nanos()),
            Err(err) => {
                let d = err.duration();
                let secs = -i128::from(d.as_secs());
                match d.subsec_nanos() {
                    0 => (secs, 0),
                    sub => (secs - 1, 1_000_000_000 - sub),
                }
            }
        };
        let unix_secs = i64::try_from(unix_secs).map_err(|_| out_of_range())?;
        let total_secs = unix_secs
            .checked_add(i64::from(offset.seconds()))
            .ok_or_else(out_of_range)?;
        let days = total_secs.div_euclid(86_400);
        let seconds_of_day = total_secs.rem_euclid(86_400);

        // Hinnant's civil_from_days counts 400-year eras starting on March 1 of year zero.
        let days = days + 719_468;
        let era = days.div_euclid(146_097);
        let day_of_era = days.rem_euclid(146_097);
        let year_of_era =
            (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let march_month = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * march_month + 2) / 5 + 1;
        let month = if march_month < 10 {
            march_month + 3
        } else {
            march_month - 9
        };
        let year = era * 400 + year_of_era + i64::from(month <= 2);
        if !(0..=9999).contains(&year) {
            return Err(out_of_range());
        }
        Ok(Self {
            year,
            month: month as u8,
            day: day as u8,
            hour: (seconds_of_day / 3600) as u8,
            minute: (seconds_of_day / 60 % 60) as u8,
            second: (seconds_of_day % 60) as u8,
            nanos,
        })
    }
}

/// Appends a BSD syslog message using local time at the supplied UTC offset.
///
/// For local socket delivery, use [`SyslogHeader::without_hostname`] to omit the hostname.
/// The tag keeps the first 32 bytes of the header's application name after removing `:`, `[`,
/// and `]`. Other punctuation is preserved, so a strict RFC 3164 receiver may read `order-api`
/// as the tag `order`. The formatter removes `:` and `]` from the process ID and encloses any
/// remaining bytes in brackets. If both fields are empty, it omits the entire `TAG[PID]: ` prefix.
///
/// The formatter appends `message` verbatim, including non-printable bytes. It does not enforce
/// the 1024-byte packet limit in [RFC 3164](https://datatracker.ietf.org/doc/html/rfc3164#section-4).
/// For receivers that enforce this limit, check the size including the header before sending.
///
/// # Errors
///
/// Returns an error if the local year is outside `0..=9999`, preserving the buffer.
pub fn format_rfc3164(
    buf: &mut Vec<u8>,
    header: &SyslogHeader,
    severity: Severity,
    time: SystemTime,
    offset: UtcOffset,
    message: &[u8],
) -> Result<(), FormatError> {
    const MONTHS: [&[u8; 3]; 12] = [
        b"Jan", b"Feb", b"Mar", b"Apr", b"May", b"Jun", b"Jul", b"Aug", b"Sep", b"Oct", b"Nov",
        b"Dec",
    ];
    let CivilTime {
        month,
        day,
        hour,
        minute,
        second,
        ..
    } = CivilTime::from_system_time(time, offset)?;
    append_priority(buf, header, severity);
    buf.extend_from_slice(MONTHS[month as usize - 1]);
    buf.extend_from_slice(&[
        b' ',
        if day < 10 { b' ' } else { b'0' + day / 10 },
        b'0' + day % 10,
        b' ',
        b'0' + hour / 10,
        b'0' + hour % 10,
        b':',
        b'0' + minute / 10,
        b'0' + minute % 10,
        b':',
        b'0' + second / 10,
        b'0' + second % 10,
    ]);
    if let Some(host) = header.hostname() {
        buf.push(b' ');
        buf.extend_from_slice(host.as_bytes());
    }
    let mut tag = header
        .app_name()
        .unwrap_or_default()
        .bytes()
        .filter(|b| !matches!(b, b':' | b'[' | b']'))
        .take(32)
        .peekable();
    let mut pid = header
        .proc_id()
        .unwrap_or_default()
        .bytes()
        .filter(|b| !matches!(b, b':' | b']'))
        .peekable();
    if tag.peek().is_some() || pid.peek().is_some() {
        buf.push(b' ');
        buf.extend(tag);
        if pid.peek().is_some() {
            buf.push(b'[');
            buf.extend(pid);
            buf.push(b']');
        }
        buf.extend_from_slice(b": ");
    } else if !message.is_empty() {
        buf.push(b' ');
    }
    buf.extend_from_slice(message);
    Ok(())
}

/// Appends an RFC 5424 message with a UTC timestamp at microsecond precision.
///
/// Valid non-ASCII UTF-8 messages receive a BOM unless already marked.
///
/// # Errors
///
/// Returns an error for an unrepresentable timestamp, duplicate structured-data IDs,
/// or an invalid message. On error the buffer retains its original contents.
pub fn format_rfc5424(
    buf: &mut Vec<u8>,
    header: &SyslogHeader,
    severity: Severity,
    time: SystemTime,
    msg_id: Option<&str>,
    sd: &[SdElement<'_>],
    message: &[u8],
) -> Result<(), FormatError> {
    let dt = CivilTime::from_system_time(time, UtcOffset::UTC)?;
    for (i, elem) in sd.iter().enumerate() {
        if sd[..i].iter().any(|prev| prev.id() == elem.id()) {
            return Err(FormatError(FormatErrorKind::DuplicateSdId));
        }
    }

    const UTF8_BOM: &[u8] = b"\xef\xbb\xbf";

    let prepend_bom = if message.is_ascii() {
        false
    } else if let Some(rest) = message.strip_prefix(UTF8_BOM) {
        if std::str::from_utf8(rest).is_err() {
            return Err(FormatError(FormatErrorKind::InvalidMessage));
        }
        false
    } else {
        std::str::from_utf8(message).is_ok()
    };

    append_priority(buf, header, severity);
    write!(
        buf,
        "1 {:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:06}Z",
        dt.year,
        dt.month,
        dt.day,
        dt.hour,
        dt.minute,
        dt.second,
        dt.nanos / 1_000
    )
    .expect("writing to a Vec cannot fail");
    for field in [header.hostname(), header.app_name(), header.proc_id()] {
        buf.push(b' ');
        buf.extend_from_slice(field.unwrap_or("-").as_bytes());
    }
    buf.push(b' ');
    let start = buf.len();
    buf.extend(header_bytes(msg_id.unwrap_or_default(), 32));
    if buf.len() == start {
        buf.push(b'-');
    }
    buf.push(b' ');
    if sd.is_empty() {
        buf.push(b'-');
    }
    for elem in sd {
        buf.push(b'[');
        buf.extend_from_slice(elem.id().as_bytes());
        for param in elem.params() {
            buf.push(b' ');
            buf.extend_from_slice(param.name().as_bytes());
            buf.extend_from_slice(b"=\"");
            let bytes = param.value().as_bytes();
            let mut start = 0;
            for (i, b) in bytes.iter().enumerate() {
                if matches!(b, b'"' | b'\\' | b']') {
                    buf.extend_from_slice(&bytes[start..i]);
                    buf.push(b'\\');
                    start = i;
                }
            }
            buf.extend_from_slice(&bytes[start..]);
            buf.push(b'"');
        }
        buf.push(b']');
    }
    if !message.is_empty() {
        buf.push(b' ');
        if prepend_bom {
            buf.extend_from_slice(UTF8_BOM);
        }
        buf.extend_from_slice(message);
    }
    Ok(())
}

#[cfg(unix)]
fn system_hostname() -> Option<String> {
    crate::posix::system_hostname()
}

#[cfg(not(unix))]
fn system_hostname() -> Option<String> {
    std::env::var("COMPUTERNAME")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
}
