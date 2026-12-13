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

//! Process-global POSIX `syslog(3)` logging.

use std::ffi::CStr;
use std::ffi::c_int;
use std::ops::BitOr;
use std::ops::BitOrAssign;
#[cfg(any(
    target_os = "solaris",
    target_os = "illumos",
    target_os = "android",
    target_os = "openbsd"
))]
use std::sync::Mutex;

use crate::Facility;
use crate::Severity;

// These libc implementations share mutable state between syslog calls.
#[cfg(any(
    target_os = "solaris",
    target_os = "illumos",
    target_os = "android",
    target_os = "openbsd"
))]
static SYSLOG_LOCK: Mutex<()> = Mutex::new(());

/// Options passed to POSIX `openlog(3)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct LogOptions(c_int);

impl LogOptions {
    /// Uses the default logging options.
    pub const EMPTY: Self = Self(0);
    /// Includes the process ID in each message.
    pub const PID: Self = Self(libc::LOG_PID);
    /// Writes to the system console if delivery fails.
    pub const CONS: Self = Self(libc::LOG_CONS);
    /// Delays opening the connection until the first message.
    pub const ODELAY: Self = Self(libc::LOG_ODELAY);
    /// Opens the connection immediately.
    pub const NDELAY: Self = Self(libc::LOG_NDELAY);
    /// Requests delivery without waiting for child processes.
    #[cfg(not(any(target_os = "aix", target_os = "haiku")))]
    pub const NOWAIT: Self = Self(libc::LOG_NOWAIT);
    /// Also writes messages to standard error.
    #[cfg(any(
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    ))]
    pub const PERROR: Self = Self(libc::LOG_PERROR);

    /// Returns the native option bits.
    pub const fn bits(self) -> c_int {
        self.0
    }

    /// Returns whether no options are set.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns whether all bits in `other` are set.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Combines two sets of options.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitOr for LogOptions {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        self.union(rhs)
    }
}

impl BitOrAssign for LogOptions {
    fn bitor_assign(&mut self, rhs: Self) {
        *self = self.union(rhs);
    }
}

fn native_facility(facility: Facility) -> libc::c_int {
    match facility {
        Facility::Kern => libc::LOG_KERN,
        Facility::User => libc::LOG_USER,
        Facility::Mail => libc::LOG_MAIL,
        Facility::Daemon => libc::LOG_DAEMON,
        Facility::Auth => libc::LOG_AUTH,
        Facility::Syslog => libc::LOG_SYSLOG,
        Facility::Lpr => libc::LOG_LPR,
        Facility::News => libc::LOG_NEWS,
        Facility::Uucp => libc::LOG_UUCP,
        #[cfg(any(
            target_os = "linux",
            target_os = "android",
            target_vendor = "apple",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd",
            target_os = "dragonfly",
            target_os = "solaris",
            target_os = "illumos",
            target_os = "aix",
            target_os = "hurd"
        ))]
        Facility::Cron => libc::LOG_CRON,
        #[cfg(any(
            target_os = "linux",
            target_os = "android",
            target_vendor = "apple",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd",
            target_os = "dragonfly"
        ))]
        Facility::AuthPriv => libc::LOG_AUTHPRIV,
        #[cfg(any(
            target_os = "linux",
            target_os = "android",
            target_vendor = "apple",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd",
            target_os = "dragonfly"
        ))]
        Facility::Ftp => libc::LOG_FTP,
        Facility::Local0 => libc::LOG_LOCAL0,
        Facility::Local1 => libc::LOG_LOCAL1,
        Facility::Local2 => libc::LOG_LOCAL2,
        Facility::Local3 => libc::LOG_LOCAL3,
        Facility::Local4 => libc::LOG_LOCAL4,
        Facility::Local5 => libc::LOG_LOCAL5,
        Facility::Local6 => libc::LOG_LOCAL6,
        Facility::Local7 => libc::LOG_LOCAL7,
        _ => libc::c_int::from(facility.code()) << 3,
    }
}

/// Configures the process-global identity, options, and default facility through `openlog(3)`.
///
/// [`Facility::Kern`] (`LOG_KERN`) is reserved for kernel messages, and how `openlog(3)` handles
/// it or non-POSIX facility codes depends on the target C library.
///
/// The C library may retain the identity pointer for subsequent writes.
pub fn openlog(ident: Option<&'static CStr>, options: LogOptions, facility: Facility) {
    #[cfg(any(
        target_os = "solaris",
        target_os = "illumos",
        target_os = "android",
        target_os = "openbsd"
    ))]
    let _guard = SYSLOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let ident = ident.map_or(std::ptr::null(), CStr::as_ptr);
    // SAFETY: ident is null or points to a NUL-terminated string with static lifetime.
    unsafe {
        libc::openlog(ident, options.bits(), native_facility(facility));
    }
}

/// Closes the process-global syslog connection through `closelog(3)`.
pub fn closelog() {
    #[cfg(any(
        target_os = "solaris",
        target_os = "illumos",
        target_os = "android",
        target_os = "openbsd"
    ))]
    let _guard = SYSLOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: closelog takes no arguments and operates on libc's process-global state.
    unsafe {
        libc::closelog();
    }
}

/// Logs a message through `syslog(3)`, replacing interior NULs with spaces.
///
/// `None` or [`Facility::Kern`] (`LOG_KERN`, reserved for kernel messages) selects the process
/// default set by `openlog(3)`, initially [`Facility::User`] (`LOG_USER`). Handling of non-POSIX
/// facility codes depends on the target C library.
pub fn syslog(facility: Option<Facility>, severity: Severity, message: impl AsRef<[u8]>) {
    syslog_bytes(facility, severity, message.as_ref());
}

fn syslog_bytes(facility: Option<Facility>, severity: Severity, message: &[u8]) {
    let priority = facility.map_or(0, native_facility)
        | match severity {
            Severity::Emergency => libc::LOG_EMERG,
            Severity::Alert => libc::LOG_ALERT,
            Severity::Critical => libc::LOG_CRIT,
            Severity::Error => libc::LOG_ERR,
            Severity::Warning => libc::LOG_WARNING,
            Severity::Notice => libc::LOG_NOTICE,
            Severity::Informational => libc::LOG_INFO,
            Severity::Debug => libc::LOG_DEBUG,
        };
    let mut stack = [0u8; 512];
    let mut heap;
    let buf = if message.len() < stack.len() {
        &mut stack[..=message.len()]
    } else {
        heap = vec![0u8; message.len() + 1];
        &mut heap[..]
    };
    for (dest, b) in buf.iter_mut().zip(message.iter().copied()) {
        *dest = if b == 0 { b' ' } else { b };
    }
    let ptr = buf.as_ptr().cast::<libc::c_char>();
    #[cfg(any(
        target_os = "solaris",
        target_os = "illumos",
        target_os = "android",
        target_os = "openbsd"
    ))]
    let _guard = SYSLOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: the constant "%s" format consumes one C string. The buffer is live for
    // the call and its final zero byte follows the entire NUL-sanitized message.
    unsafe {
        libc::syslog(priority, c"%s".as_ptr(), ptr);
    }
}

pub(crate) fn system_hostname() -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: buf is writable for the full length passed to gethostname.
    if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len() as _) } != 0 {
        return None;
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    (end != 0).then(|| String::from_utf8_lossy(&buf[..end]).into_owned())
}
