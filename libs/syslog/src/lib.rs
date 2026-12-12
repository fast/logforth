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

//! Syslog priorities, message formatting, and delivery.
//!
//! Combine a [`Facility`] and [`Severity`] to encode the priority of an RFC 3164 or
//! RFC 5424 message. Both formatters append to a caller-owned byte buffer. [`Sender`]
//! delivers these bytes over datagram sockets or framed, reconnectable streams. [`TcpTlsSender`]
//! supports RFC 5425 TLS over TCP. On Unix, the `posix` module also provides the process-global
//! POSIX `syslog(3)` backend.
//!
//! # Examples
//!
//! ```
//! use std::time::UNIX_EPOCH;
//!
//! use logforth_syslog::Severity;
//! use logforth_syslog::SyslogContext;
//! use logforth_syslog::format_rfc5424;
//!
//! let mut buf = Vec::new();
//! format_rfc5424(
//!     &mut buf,
//!     &SyslogContext::empty(),
//!     Severity::Notice,
//!     UNIX_EPOCH,
//!     None,
//!     &[],
//!     b"ready",
//! )?;
//! assert_eq!(buf, b"<13>1 1970-01-01T00:00:00.000000Z - - - - - ready");
//! # Ok::<(), logforth_syslog::FormatError>(())
//! ```

#![cfg_attr(docsrs, feature(doc_cfg))]
#![deny(missing_docs)]

#[cfg(unix)]
#[expect(
    unsafe_code,
    reason = "POSIX syslog(3) and gethostname(3) FFI require libc calls"
)]
pub mod posix;

mod format;
pub use self::format::FormatError;
pub use self::format::FormatErrorKind;
pub use self::format::SdElement;
pub use self::format::SdParam;
pub use self::format::SyslogContext;
pub use self::format::UtcOffset;
pub use self::format::format_rfc3164;
pub use self::format::format_rfc5424;

mod priority;
pub use self::priority::Facility;
pub use self::priority::ParseError;
pub use self::priority::Severity;

mod sender;
pub use self::sender::Framing;
pub use self::sender::Sender;
pub use self::sender::TcpSender;
pub use self::sender::TcpTlsSender;
pub use self::sender::UdpSender;
#[cfg(unix)]
pub use self::sender::UnixDatagramSender;
#[cfg(unix)]
pub use self::sender::UnixStreamSender;
