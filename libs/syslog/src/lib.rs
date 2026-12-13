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

#![cfg_attr(docsrs, feature(doc_cfg))]
#![deny(missing_docs)]

//! Syslog priorities, message formatting, and delivery.
//!
//! Encode priorities from [`Facility`] and [`Severity`], format [RFC 3164] ([`format_rfc3164`])
//! or [RFC 5424] ([`format_rfc5424`]) bytes into a reusable buffer with [`SyslogHeader`], and
//! deliver them through [`UdpSender`], [`TcpSender`] ([RFC 6587] [`Framing`]), [`TcpTlsSender`]
//! ([RFC 5425]), or the unified [`Sender`] enum.
//!
//! On Unix (`cfg(unix)`), this crate also provides local Unix domain socket senders
//! (`UnixDatagramSender`, `UnixStreamSender`, `Sender::unix`) and the process-global `posix`
//! `syslog(3)` module.
//!
//! [RFC 3164]: https://datatracker.ietf.org/doc/html/rfc3164
//! [RFC 5424]: https://datatracker.ietf.org/doc/html/rfc5424
//! [RFC 5425]: https://datatracker.ietf.org/doc/html/rfc5425
//! [RFC 6587]: https://datatracker.ietf.org/doc/html/rfc6587
//!
//! # Examples
//!
//! ```
//! use std::time::UNIX_EPOCH;
//!
//! use logforth_syslog::Severity;
//! use logforth_syslog::SyslogHeader;
//! use logforth_syslog::format_rfc5424;
//!
//! let mut buf = Vec::new();
//! format_rfc5424(
//!     &mut buf,
//!     &SyslogHeader::empty(),
//!     Severity::Notice,
//!     UNIX_EPOCH,
//!     None,
//!     &[],
//!     b"ready",
//! )?;
//! assert_eq!(buf, b"<13>1 1970-01-01T00:00:00.000000Z - - - - - ready");
//! # Ok::<(), logforth_syslog::FormatError>(())
//! ```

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
pub use self::format::SyslogHeader;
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
