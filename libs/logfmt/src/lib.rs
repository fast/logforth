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

//! A dependency-free [`logfmt`](https://brandur.org/logfmt) (`key=value`) encoder and decoder.
//!
//! `logfmt` originated in Heroku's router and operational log conventions (documented and named by
//! Brandur Leach in [*logfmt*](https://brandur.org/logfmt) and early Go tooling in
//! [`kr/logfmt`](https://github.com/kr/logfmt)). This crate follows the encoding and decoding
//! conventions of [`go-logfmt/logfmt`](https://github.com/go-logfmt/logfmt):
//!
//! - [`write_key`], [`write_value`], [`write_null`], and [`write_display_value`] append keys and
//!   values to a caller-supplied buffer, quoting and escaping values only when needed. Only
//!   [`write_display_value`] allocates, and only when a formatted value needs escaping. Callers
//!   write the separator between pairs.
//! - [`Decoder`] iterates over the key/value pairs of a single line, borrowing from the input
//!   unless a quoted value contains escape sequences, and reports [`SyntaxError`]s with byte
//!   offsets.
//!
//! # Examples
//!
//! ```
//! use std::borrow::Cow;
//!
//! use logforth_logfmt::Decoder;
//! use logforth_logfmt::write_key;
//! use logforth_logfmt::write_value;
//!
//! let mut buf = Vec::new();
//! write_key(&mut buf, "msg").unwrap();
//! write_value(&mut buf, "hello world");
//! buf.push(b' ');
//! write_key(&mut buf, "port").unwrap();
//! write_value(&mut buf, "8080");
//! assert_eq!(buf, br#"msg="hello world" port=8080"#);
//!
//! let line = std::str::from_utf8(&buf).unwrap();
//! let pairs = Decoder::new(line).collect::<Result<Vec<_>, _>>().unwrap();
//! assert_eq!(
//!     pairs,
//!     [
//!         ("msg", Cow::from("hello world")),
//!         ("port", Cow::from("8080"))
//!     ],
//! );
//! ```

#![cfg_attr(docsrs, feature(doc_cfg))]
#![deny(missing_docs)]

mod decode;
pub use self::decode::Decoder;
pub use self::decode::SyntaxError;
pub use self::decode::SyntaxErrorKind;

mod encode;
pub use self::encode::InvalidKeyError;
pub use self::encode::write_display_value;
pub use self::encode::write_key;
pub use self::encode::write_null;
pub use self::encode::write_value;
