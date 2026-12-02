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

#![cfg(unix)]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![deny(missing_docs)]

//! Native `systemd-journald` appender for Logforth on Unix systems.
//!
//! [`Journald`] encodes each [`Record`] directly in the
//! [native journal protocol](https://systemd.io/JOURNAL_NATIVE_PROTOCOL/) and sends it over an
//! unconnected Unix datagram socket without spawning background threads or formatting through a
//! text [`Layout`](logforth_core::Layout).
//!
//! This crate is available on Unix targets (`cfg(unix)`). On non-Unix targets it compiles as an
//! empty crate so multi-platform workspaces can keep `logforth-append-journald` enabled.
//!
//! # Examples
//!
//! Connect to the local `systemd-journald` socket at `/run/systemd/journal/socket`:
//!
//! ```no_run
//! use logforth_append_journald::Journald;
//! use logforth_core::LoggerBuilder;
//! use logforth_core::record::Level;
//! use logforth_core::record::LevelFilter;
//!
//! let journald = Journald::new()?
//!     .with_syslog_identifier("my-service")
//!     .with_extra_field("VERSION", env!("CARGO_PKG_VERSION"));
//!
//! let logger = LoggerBuilder::new()
//!     .dispatch(|d| {
//!         d.filter(LevelFilter::MoreSevereEqual(Level::Info))
//!             .append(journald)
//!     })
//!     .build();
//!
//! logforth_core::info!(logger, ["request_id" = 42u64], "service started");
//! # Ok::<(), logforth_core::Error>(())
//! ```

use std::borrow::Cow;
use std::io::Write as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::net::UnixDatagram;
use std::path::Path;
use std::path::PathBuf;

use logforth_core::Append;
use logforth_core::Diagnostic;
use logforth_core::Error;
use logforth_core::kv::KeyView;
use logforth_core::kv::ValueView;
use logforth_core::record::Level;
use logforth_core::record::Record;

use crate::field::FieldName;
use crate::field::put_field_bytes;
use crate::field::put_field_length_encoded;

mod field;
#[cfg(target_os = "linux")]
#[expect(
    unsafe_code,
    reason = "journald large-payload transport requires libc memfd and sendmsg FFI"
)]
mod memfd;

const DEFAULT_JOURNALD_PATH: &str = "/run/systemd/journal/socket";
const INITIAL_BUFFER_CAPACITY: usize = 256;

fn current_exe_identifier() -> Option<String> {
    let executable = std::env::current_exe().ok()?;
    Some(executable.file_name()?.to_string_lossy().into_owned())
}

fn validate_socket_path(path: &Path) -> Result<(), Error> {
    let bytes = path.as_os_str().as_bytes();
    if bytes.is_empty() {
        return Err(Error::new("journald socket path must not be empty"));
    }
    if bytes.contains(&0) {
        return Err(Error::new(
            "journald socket path must not contain NUL bytes",
        ));
    }
    Ok(())
}

/// A `systemd-journald` appender speaking the native journal datagram protocol.
///
/// ## Transport and journal access
///
/// [`Journald::new`] targets `/run/systemd/journal/socket` (and [`Journald::from_socket_path`]
/// targets a custom Unix datagram socket). Construction sends an empty probe datagram, which
/// `systemd-journald` discards, so missing or unlistened sockets fail immediately (for example,
/// inside containers where the host journal socket is not mounted).
///
/// Each record is sent via `send_to` on an unconnected [`UnixDatagram`], allowing the appender to
/// survive `systemd-journald` restarts transparently. On Linux, entries that exceed the Unix
/// datagram size limit (`EMSGSIZE`) fall back to writing a sealed `memfd` and passing its file
/// descriptor via `SCM_RIGHTS`. On non-Linux Unix targets, oversized entries return an [`Error`].
///
/// ## Standard fields
///
/// Every entry includes the following [standard journal fields]:
///
/// - `PRIORITY`: Decimal syslog severity priority derived from [`Record::level`] (see below).
/// - `MESSAGE`: Formatted [`Record::payload`].
/// - `SYSLOG_PID`: Process ID from [`std::process::id`].
/// - `SYSLOG_IDENTIFIER`: Process identifier when non-empty (defaults to the current executable
///   file name; see [`Journald::with_syslog_identifier`]).
/// - `CODE_FILE`: [`Record::file`], when present.
/// - `CODE_LINE`: [`Record::line`], when present.
///
/// It also emits `CODE_MODULE` from [`Record::module_path`] when present.
///
/// [standard journal fields]: https://www.freedesktop.org/software/systemd/man/systemd.journal-fields.html
///
/// ## Log levels and priorities
///
/// [`Level`] maps to journal (`syslog`) decimal priority values following the OpenTelemetry
/// severity mapping:
///
/// - `Level::Fatal`..=`Level::Fatal4` -> `"0"` (`emerg`)
/// - `Level::Error3` | `Level::Error4` -> `"1"` (`alert`)
/// - `Level::Error2` -> `"2"` (`crit`)
/// - `Level::Error` -> `"3"` (`err`)
/// - `Level::Warn`..=`Level::Warn4` -> `"4"` (`warning`)
/// - `Level::Info2`..=`Level::Info4` -> `"5"` (`notice`)
/// - `Level::Info` -> `"6"` (`info`)
/// - `Level::Debug`..=`Level::Debug4` | `Level::Trace`..=`Level::Trace4` -> `"7"` (`debug`)
///
/// ## Structured fields and key mangling
///
/// [`Record::key_values`], active [`Diagnostic`] entries, and global extra fields registered via
/// [`Journald::with_extra_field`] or [`Journald::with_extra_fields`] are emitted as structured
/// journal fields. Explicit [`Record::key_values`] entries take precedence over [`Diagnostic`]
/// entries with the same raw key name (distinct raw keys that sanitize or truncate to the same
/// journal field name are both emitted as multi-value fields). [`ValueView::Bytes`] values are
/// written as raw binary payloads; all other values are formatted via
/// [`Display`](std::fmt::Display).
///
/// `systemd-journald` restricts client field names to ASCII uppercase letters, digits, and `_`,
/// reserves leading `_` names for trusted daemon-injected fields (such as `_PID` and
/// `_SYSTEMD_UNIT`), and caps field names at 64 bytes (see [`journal_field_valid`]):
///
/// 1. Empty keys become `EMPTY`.
/// 2. ASCII lowercase letters are converted to uppercase, and any character outside `A`..=`Z`,
///    `0`..=`9`, and `_` is replaced with `_`.
/// 3. Keys starting with `_` or `0`..=`9` after sanitization are prefixed with `ESCAPED_`.
/// 4. Field names are truncated to 64 bytes.
///
/// [`journal_field_valid`]: https://github.com/systemd/systemd/blob/v256.7/src/libsystemd/sd-journal/journal-file.c#L1703
#[derive(Debug)]
pub struct Journald {
    /// Unconnected datagram socket used to send entries to `socket_path`.
    socket: UnixDatagram,
    /// Target journald Unix datagram socket path.
    socket_path: Cow<'static, Path>,
    /// Preformatted extra fields appended to every log entry.
    extra_fields: Vec<u8>,
    /// Syslog identifier (`SYSLOG_IDENTIFIER`).
    syslog_identifier: String,
}

impl Journald {
    /// Constructs a journald appender targeting `/run/systemd/journal/socket`.
    ///
    /// # Errors
    ///
    /// Returns an error if the Unix datagram socket cannot be opened or if sending an initial empty
    /// probe datagram to `/run/systemd/journal/socket` fails.
    pub fn new() -> Result<Self, Error> {
        Self::open(Cow::Borrowed(Path::new(DEFAULT_JOURNALD_PATH)))
    }

    /// Constructs a journald appender targeting a custom Unix datagram `socket_path`.
    ///
    /// # Errors
    ///
    /// Returns an error if `socket_path` is empty, contains NUL bytes, cannot be opened, or rejects
    /// the initial empty probe datagram.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::os::unix::net::UnixDatagram;
    ///
    /// use logforth_append_journald::Journald;
    ///
    /// let dir = std::env::temp_dir();
    /// let sock_path = dir.join(format!("logforth-journald-doc-{}.sock", std::process::id()));
    /// let _ = std::fs::remove_file(&sock_path);
    /// let _listener = UnixDatagram::bind(&sock_path).unwrap();
    ///
    /// let appender = Journald::from_socket_path(&sock_path).unwrap();
    /// assert_eq!(appender.socket_path(), sock_path.as_path());
    ///
    /// let _ = std::fs::remove_file(&sock_path);
    /// ```
    pub fn from_socket_path(socket_path: impl Into<PathBuf>) -> Result<Self, Error> {
        let socket_path = socket_path.into();
        validate_socket_path(&socket_path)?;
        Self::open(Cow::Owned(socket_path))
    }

    fn open(socket_path: Cow<'static, Path>) -> Result<Self, Error> {
        let socket = UnixDatagram::unbound()
            .map_err(|err| Error::new("failed to open journald socket").with_source(err))?;
        let appender = Self {
            socket,
            socket_path,
            extra_fields: Vec::new(),
            syslog_identifier: current_exe_identifier().unwrap_or_default(),
        };
        // Probe connectivity with an empty datagram, which journald discards while surfacing
        // missing socket paths or unlistened sockets immediately.
        appender.send_payload(&[])?;
        Ok(appender)
    }

    /// Returns the target Unix datagram socket path.
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Appends a static custom journal field to every log entry, in registration order.
    ///
    /// `name` is sanitized using the key-mangling rules documented on [`Journald`]. Avoid reusing
    /// standard journal fields such as `MESSAGE` or `PRIORITY`; although journald permits multiple
    /// values per field, tools such as `journalctl` typically display only the first `MESSAGE` or
    /// turn repeated keys into JSON arrays.
    ///
    /// `value` may contain arbitrary bytes (newlines automatically switch to length-prefixed
    /// binary encoding).
    pub fn with_extra_field<K: AsRef<str>, V: AsRef<[u8]>>(mut self, name: K, value: V) -> Self {
        put_field_bytes(
            &mut self.extra_fields,
            FieldName::WriteEscaped(name.as_ref()),
            value.as_ref(),
        );
        self
    }

    /// Appends multiple static custom journal fields to every log entry.
    ///
    /// See [`Self::with_extra_field`] for field name sanitization and value encoding details.
    pub fn with_extra_fields<I, K, V>(mut self, extra_fields: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<[u8]>,
    {
        for (name, value) in extra_fields {
            put_field_bytes(
                &mut self.extra_fields,
                FieldName::WriteEscaped(name.as_ref()),
                value.as_ref(),
            );
        }
        self
    }

    /// Sets the `SYSLOG_IDENTIFIER` field (`journalctl -t <identifier>`) for this appender.
    ///
    /// Unlike `_SYSTEMD_UNIT` (`journalctl -u`), `SYSLOG_IDENTIFIER` is an untrusted client field
    /// that applications can set freely to distinguish components within a unit or processes run
    /// outside a dedicated unit. Pass `""` to omit `SYSLOG_IDENTIFIER`; defaults to the current
    /// executable file name when available.
    pub fn with_syslog_identifier(mut self, identifier: impl Into<String>) -> Self {
        self.syslog_identifier = identifier.into();
        self
    }

    /// Returns the `SYSLOG_IDENTIFIER` value in use (empty when omitted).
    pub fn syslog_identifier(&self) -> &str {
        &self.syslog_identifier
    }

    fn send_payload(&self, payload: &[u8]) -> Result<usize, Error> {
        self.socket
            .send_to(payload, &self.socket_path)
            .or_else(|err| {
                if Some(libc::EMSGSIZE) == err.raw_os_error() {
                    self.send_large_payload(payload)
                } else {
                    Err(Error::new("failed to send payload to journald").with_source(err))
                }
            })
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    fn send_large_payload(&self, _payload: &[u8]) -> Result<usize, Error> {
        Err(Error::new("large payloads not supported on non-Linux OS"))
    }

    /// Send large payloads to journald via a sealed `memfd`.
    #[cfg(target_os = "linux")]
    fn send_large_payload(&self, payload: &[u8]) -> Result<usize, Error> {
        memfd::send_large_payload(&self.socket, &self.socket_path, payload)
            .map_err(|err| Error::new("failed to send payload via memfd").with_source(err))
    }
}

fn level_to_priority(level: Level) -> &'static [u8] {
    // Follow syslog severity levels and the OpenTelemetry SeverityNumber mapping guideline:
    // https://opentelemetry.io/docs/specs/otel/logs/data-model-appendix/#appendix-b-severitynumber-example-mappings
    match level {
        Level::Fatal | Level::Fatal2 | Level::Fatal3 | Level::Fatal4 => b"0", // Emergency
        Level::Error3 | Level::Error4 => b"1",                                // Alert
        Level::Error2 => b"2",                                                // Critical
        Level::Error => b"3",                                                 // Error
        Level::Warn | Level::Warn2 | Level::Warn3 | Level::Warn4 => b"4",     // Warning
        Level::Info2 | Level::Info3 | Level::Info4 => b"5",                   // Notice
        Level::Info => b"6",                                                  // Informational
        Level::Debug
        | Level::Debug2
        | Level::Debug3
        | Level::Debug4
        | Level::Trace
        | Level::Trace2
        | Level::Trace3
        | Level::Trace4 => b"7", // Debug
    }
}

impl Append for Journald {
    fn append(&self, record: &Record, diags: &dyn Diagnostic) -> Result<(), Error> {
        let mut buffer = Vec::with_capacity(INITIAL_BUFFER_CAPACITY + self.extra_fields.len());

        put_field_bytes(
            &mut buffer,
            FieldName::WellFormed("PRIORITY"),
            level_to_priority(record.level()),
        );
        if let Some(payload) = record.payload_static() {
            put_field_length_encoded(&mut buffer, FieldName::WellFormed("MESSAGE"), payload);
        } else {
            put_field_length_encoded(
                &mut buffer,
                FieldName::WellFormed("MESSAGE"),
                record.payload(),
            );
        }

        writeln!(&mut buffer, "SYSLOG_PID={}", std::process::id()).unwrap();
        if !self.syslog_identifier.is_empty() {
            put_field_bytes(
                &mut buffer,
                FieldName::WellFormed("SYSLOG_IDENTIFIER"),
                self.syslog_identifier.as_bytes(),
            );
        }
        if let Some(file) = record.file() {
            put_field_bytes(
                &mut buffer,
                FieldName::WellFormed("CODE_FILE"),
                file.as_bytes(),
            );
        }
        if let Some(module) = record.module_path() {
            put_field_bytes(
                &mut buffer,
                FieldName::WellFormed("CODE_MODULE"),
                module.as_bytes(),
            );
        }
        if let Some(line) = record.line() {
            writeln!(&mut buffer, "CODE_LINE={line}").unwrap();
        }

        let kvs = record.key_values();
        kvs.visit(&mut |key: KeyView, value: ValueView| {
            put_field_length_encoded(&mut buffer, FieldName::WriteEscaped(key.as_str()), value);
            Ok(())
        })?;
        diags.visit(&mut |key: KeyView, value: ValueView| {
            if kvs.get(key.as_str()).is_some() {
                return Ok(());
            }
            put_field_length_encoded(&mut buffer, FieldName::WriteEscaped(key.as_str()), value);
            Ok(())
        })?;

        buffer.extend_from_slice(&self.extra_fields);
        self.send_payload(&buffer)?;
        Ok(())
    }

    fn flush(&self) -> Result<(), Error> {
        // `UnixDatagram` sends each entry synchronously without user-space buffering.
        Ok(())
    }
}
