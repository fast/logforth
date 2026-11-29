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

//! Appender for integrating with systemd's journald.

#![cfg(unix)]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![deny(missing_docs)]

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

/// A systemd journal appender.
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
    /// Construct a journald appender targeting `/run/systemd/journal/socket`.
    ///
    /// Fails if the socket cannot be opened or if the journald socket path is unreachable.
    pub fn new() -> Result<Self, Error> {
        Self::open(Cow::Borrowed(Path::new(DEFAULT_JOURNALD_PATH)))
    }

    /// Construct a journald appender targeting a custom Unix datagram `socket_path`.
    ///
    /// Fails if `socket_path` is empty, contains NUL bytes, cannot be opened, or has no listener.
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

    /// Return the target Unix datagram socket path.
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Add an extra field to be appended to every log entry.
    pub fn with_extra_field<K: AsRef<str>, V: AsRef<[u8]>>(mut self, name: K, value: V) -> Self {
        put_field_bytes(
            &mut self.extra_fields,
            FieldName::WriteEscaped(name.as_ref()),
            value.as_ref(),
        );
        self
    }

    /// Add extra fields to be appended to every log entry.
    ///
    /// See [`Self::with_extra_field`] for details.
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

    /// Set the syslog identifier (`SYSLOG_IDENTIFIER`) for this appender.
    ///
    /// Pass an empty string (`""`) to omit `SYSLOG_IDENTIFIER`. Defaults to the file name of the
    /// current executable, if available.
    pub fn with_syslog_identifier(mut self, identifier: impl Into<String>) -> Self {
        self.syslog_identifier = identifier.into();
        self
    }

    /// Return the syslog identifier in use.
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
