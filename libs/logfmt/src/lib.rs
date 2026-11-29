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

//! Dependency-free [`logfmt`](https://brandur.org/logfmt) (`key=value`) encoder and decoder.
//!
//! `logforth-logfmt` is `#![no_std]` (requiring only `alloc`) and implements symmetric `logfmt`
//! encoding and decoding modeled on Brandur Leach's [*logfmt*](https://brandur.org/logfmt),
//! [`kr/logfmt`](https://github.com/kr/logfmt), and
//! [`go-logfmt/logfmt`](https://github.com/go-logfmt/logfmt):
//! - [`Encoder`] streams `key=value` pairs and bare `key` flags directly into a caller-supplied
//!   `Vec<u8>` or `String` without per-field heap allocations (aside from a rare `String` fallback
//!   when a `Display`/`Debug` prefix contains more than eight backslashes ahead of its first
//!   special character), separating pairs with single ASCII spaces and quoting or escaping values
//!   only when required.
//! - [`Decoder`] iterates over the pairs in a single `logfmt` line (use
//!   `input.lines().map(Decoder::new)` for multi-line streams to preserve record boundaries),
//!   borrowing unescaped strings directly from the input slice, distinguishing bare flags and
//!   unquoted `null` from quoted strings via [`DecodedValue`], and reporting [`DecodeError`]s with
//!   zero-based byte offsets.
//!
//! # Format overview
//!
//! Each record is a sequence of pairs separated by runs of ASCII whitespace or C0 control bytes
//! (`<= 0x20`):
//! - **Keys** are unquoted sequences of bytes `> 0x20` excluding `'='`, `'"'`, and `U+FFFD`.
//!   [`Encoder`] strips Unicode whitespace, Unicode control characters, `'='`, `'"'`, and `U+FFFD`
//!   from keys, returning [`EncodeErrorKind::InvalidKey`] without modifying the buffer if nothing
//!   remains.
//! - **Values** after `'='` are either unquoted tokens (bytes `> 0x20` excluding `'='` and `'"'`)
//!   or double-quoted strings supporting `\"`, `\\`, `\/`, `\'`, `\b`, `\f`, `\n`, `\r`, `\t`, and
//!   `\uXXXX` escapes (including UTF-16 surrogate pairs). Unescaped ASCII control bytes (`< 0x20`)
//!   inside quotes are rejected with [`DecodeErrorKind::UnescapedControlChar`].
//! - **Null, empty strings, and bare flags**: [`Value::Null`] (and `None`) encodes as unquoted
//!   `key=null` while the literal string `"null"` encodes as `key="null"`. [`DecodedValue`]
//!   preserves [`DecodedValue::Bare`] (`key`), [`DecodedValue::Null`] (`key=null`), and
//!   [`DecodedValue::Str`] (`key=v`, `key="v"`, `key=`, `key=""`, `key="null"`) for lossless
//!   round-trips via [`Encoder::encode_decoded`], while [`DecodedValue::as_str`] and
//!   [`DecodedValue::into_cow`] expose the flat string view used by `go-logfmt` and Grafana Loki.
//!
//! # Examples
//!
//! ```
//! use logforth_logfmt::DecodedValue;
//! use logforth_logfmt::Decoder;
//! use logforth_logfmt::Encoder;
//!
//! let mut line = String::new();
//! let mut enc = Encoder::new(&mut line);
//! enc.encode_pair("level", "INFO").unwrap();
//! enc.encode_pair("port", 8080).unwrap();
//! enc.encode_pair("msg", "hello \"world\"").unwrap();
//! enc.encode_pair("tenant", None::<&str>).unwrap();
//! enc.encode_flag("retry").unwrap();
//! assert_eq!(
//!     line,
//!     r#"level=INFO port=8080 msg="hello \"world\"" tenant=null retry"#
//! );
//!
//! let pairs: Vec<_> = Decoder::new(&line).collect::<Result<_, _>>().unwrap();
//! assert_eq!(pairs[0], ("level", DecodedValue::Str("INFO".into())));
//! assert_eq!(pairs[2].1.as_str(), "hello \"world\"");
//! assert!(pairs[3].1.is_null());
//! assert!(pairs[4].1.is_bare());
//! ```

#![no_std]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![deny(missing_docs)]

extern crate alloc;

mod decode;
pub use self::decode::DecodeError;
pub use self::decode::DecodeErrorKind;
pub use self::decode::DecodedValue;
pub use self::decode::Decoder;

mod encode;
pub use self::encode::Buffer;
pub use self::encode::EncodeError;
pub use self::encode::EncodeErrorKind;
pub use self::encode::Encoder;
pub use self::encode::Value;
