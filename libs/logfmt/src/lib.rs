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
//! Create an [`Encoder`] with `Encoder::new(&mut buf)` for each record. It appends space-separated
//! fields to the buffer. For multi-line streams, append `b'\n'` after each record.
//! The encoder strips whitespace, control characters, `=`, and `"` from keys and returns
//! [`EncodeErrorKind::InvalidKey`] if nothing remains. String values containing any of these
//! characters and the literal string `"null"` are quoted. [`Encoder::encode_null`] writes an
//! unquoted `null`.
//!
//! [`Decoder::new(line)`][Decoder::new] yields `Result<(&str, Cow<str>), DecodeError>`.
//! Keys and unescaped values borrow from the input. Quoted values with escapes are unescaped
//! into owned strings. Bare keys and empty values both decode to `""`, and quoted and unquoted
//! `null` both decode to `"null"`. Re-encoding these flat strings with [`Encoder::encode_str`]
//! normalizes `k` to `k=` and `k=null` to `k="null"`. Syntax errors carry zero-based byte offsets.
//!
//! # Examples
//!
//! `String::from_utf8(buf)` converts the encoded buffer into a string without copying.
//!
//! ```
//! use std::borrow::Cow;
//!
//! use logforth_logfmt::Decoder;
//! use logforth_logfmt::Encoder;
//!
//! let mut buf = Vec::new();
//! let mut enc = Encoder::new(&mut buf);
//! enc.encode_str("msg", "hello world")?;
//! enc.encode("port", 8080)?;
//! enc.encode_null("tenant")?;
//! let line = String::from_utf8(buf)?;
//! assert_eq!(line, r#"msg="hello world" port=8080 tenant=null"#);
//!
//! let pairs = Decoder::new(&line).collect::<Result<Vec<_>, _>>()?;
//! assert_eq!(
//!     pairs,
//!     [
//!         ("msg", Cow::Borrowed("hello world")),
//!         ("port", Cow::Borrowed("8080")),
//!         ("tenant", Cow::Borrowed("null")),
//!     ]
//! );
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

#![no_std]
#![cfg_attr(docsrs, feature(doc_cfg))]
#![deny(missing_docs)]

extern crate alloc;

mod decode;
pub use self::decode::DecodeError;
pub use self::decode::DecodeErrorKind;
pub use self::decode::Decoder;

mod encode;
pub use self::encode::EncodeError;
pub use self::encode::EncodeErrorKind;
pub use self::encode::Encoder;
