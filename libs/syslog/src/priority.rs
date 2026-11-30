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
use std::str::FromStr;

/// RFC 5424 facility codes.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Facility {
    /// Kernel messages.
    Kern = 0,
    /// User-level messages.
    #[default]
    User = 1,
    /// Mail subsystem.
    Mail = 2,
    /// System daemons.
    Daemon = 3,
    /// Security and authorization.
    Auth = 4,
    /// Internal syslog messages.
    Syslog = 5,
    /// Line printer subsystem.
    Lpr = 6,
    /// Network news subsystem.
    News = 7,
    /// Unix-to-Unix copy subsystem.
    Uucp = 8,
    /// Clock daemon.
    Cron = 9,
    /// Private security and authorization.
    AuthPriv = 10,
    /// FTP daemon.
    Ftp = 11,
    /// Network Time Protocol.
    Ntp = 12,
    /// Log audit.
    LogAudit = 13,
    /// Log alert.
    LogAlert = 14,
    /// Clock daemon (second facility).
    Clock = 15,
    /// Local use 0.
    Local0 = 16,
    /// Local use 1.
    Local1 = 17,
    /// Local use 2.
    Local2 = 18,
    /// Local use 3.
    Local3 = 19,
    /// Local use 4.
    Local4 = 20,
    /// Local use 5.
    Local5 = 21,
    /// Local use 6.
    Local6 = 22,
    /// Local use 7.
    Local7 = 23,
}

impl Facility {
    /// Returns the numeric facility code.
    pub const fn code(self) -> u8 {
        self as u8
    }

    /// Returns the facility associated with a standard code.
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Kern),
            1 => Some(Self::User),
            2 => Some(Self::Mail),
            3 => Some(Self::Daemon),
            4 => Some(Self::Auth),
            5 => Some(Self::Syslog),
            6 => Some(Self::Lpr),
            7 => Some(Self::News),
            8 => Some(Self::Uucp),
            9 => Some(Self::Cron),
            10 => Some(Self::AuthPriv),
            11 => Some(Self::Ftp),
            12 => Some(Self::Ntp),
            13 => Some(Self::LogAudit),
            14 => Some(Self::LogAlert),
            15 => Some(Self::Clock),
            16 => Some(Self::Local0),
            17 => Some(Self::Local1),
            18 => Some(Self::Local2),
            19 => Some(Self::Local3),
            20 => Some(Self::Local4),
            21 => Some(Self::Local5),
            22 => Some(Self::Local6),
            23 => Some(Self::Local7),
            _ => None,
        }
    }

    /// Returns the canonical lowercase name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Kern => "kern",
            Self::User => "user",
            Self::Mail => "mail",
            Self::Daemon => "daemon",
            Self::Auth => "auth",
            Self::Syslog => "syslog",
            Self::Lpr => "lpr",
            Self::News => "news",
            Self::Uucp => "uucp",
            Self::Cron => "cron",
            Self::AuthPriv => "authpriv",
            Self::Ftp => "ftp",
            Self::Ntp => "ntp",
            Self::LogAudit => "audit",
            Self::LogAlert => "alert",
            Self::Clock => "clock",
            Self::Local0 => "local0",
            Self::Local1 => "local1",
            Self::Local2 => "local2",
            Self::Local3 => "local3",
            Self::Local4 => "local4",
            Self::Local5 => "local5",
            Self::Local6 => "local6",
            Self::Local7 => "local7",
        }
    }

    /// Encodes the facility and severity in a syslog priority.
    pub const fn priority(self, severity: Severity) -> u8 {
        (self.code() << 3) | severity.code()
    }
}

impl fmt::Display for Facility {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Facility {
    type Err = ParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        for code in 0..=23 {
            if let Some(value) = Self::from_code(code)
                && value.as_str().eq_ignore_ascii_case(s)
            {
                return Ok(value);
            }
        }
        for (alias, value) in [
            ("kernel", Self::Kern),
            ("security", Self::Auth),
            ("auth-priv", Self::AuthPriv),
            ("logaudit", Self::LogAudit),
            ("logalert", Self::LogAlert),
            ("cron2", Self::Clock),
        ] {
            if alias.eq_ignore_ascii_case(s) {
                return Ok(value);
            }
        }
        Err(ParseError("unknown syslog facility"))
    }
}

/// RFC 5424 severity codes.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Severity {
    /// System is unusable.
    Emergency = 0,
    /// Immediate action required.
    Alert = 1,
    /// Critical conditions.
    Critical = 2,
    /// Error conditions.
    Error = 3,
    /// Warning conditions.
    Warning = 4,
    /// Normal but significant conditions.
    Notice = 5,
    /// Informational messages.
    Informational = 6,
    /// Debug-level messages.
    Debug = 7,
}

impl Severity {
    /// Returns the numeric severity code.
    pub const fn code(self) -> u8 {
        self as u8
    }

    /// Returns the severity associated with a standard code.
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Emergency),
            1 => Some(Self::Alert),
            2 => Some(Self::Critical),
            3 => Some(Self::Error),
            4 => Some(Self::Warning),
            5 => Some(Self::Notice),
            6 => Some(Self::Informational),
            7 => Some(Self::Debug),
            _ => None,
        }
    }

    /// Returns the canonical lowercase name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Emergency => "emerg",
            Self::Alert => "alert",
            Self::Critical => "crit",
            Self::Error => "err",
            Self::Warning => "warning",
            Self::Notice => "notice",
            Self::Informational => "info",
            Self::Debug => "debug",
        }
    }
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Severity {
    type Err = ParseError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        for code in 0..=7 {
            if let Some(value) = Self::from_code(code)
                && value.as_str().eq_ignore_ascii_case(s)
            {
                return Ok(value);
            }
        }
        for (alias, value) in [
            ("emergency", Self::Emergency),
            ("panic", Self::Emergency),
            ("critical", Self::Critical),
            ("error", Self::Error),
            ("warn", Self::Warning),
            ("informational", Self::Informational),
        ] {
            if alias.eq_ignore_ascii_case(s) {
                return Ok(value);
            }
        }
        Err(ParseError("unknown syslog severity"))
    }
}

/// An unrecognized syslog facility or severity name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParseError(&'static str);

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for ParseError {}
