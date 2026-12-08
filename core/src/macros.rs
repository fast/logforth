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

#[doc(hidden)]
pub mod __private {
    use std::fmt;

    use crate::Logger;
    use crate::kv::Key;
    use crate::kv::KeyValues;
    use crate::kv::LogValue;
    use crate::kv::Value;
    use crate::record::Level;
    use crate::record::RecordBuilder;

    #[derive(Debug, Clone, Copy)]
    pub struct SourceFile {
        module_path: &'static str,
        file: &'static str,
    }

    impl SourceFile {
        pub const fn new(module_path: &'static str, file: &'static str) -> Self {
            Self { module_path, file }
        }
    }

    #[derive(Debug, Clone, Copy)]
    pub struct Location {
        source: &'static SourceFile,
        line: u32,
        column: u32,
    }

    impl Location {
        pub const fn new(source: &'static SourceFile, line: u32, column: u32) -> Self {
            Self {
                source,
                line,
                column,
            }
        }
    }

    #[inline(never)]
    pub fn log(
        logger: &Logger,
        level: Level,
        loc: &'static Location,
        kvs: &[(Key<'_>, Value<'_>)],
        payload: fmt::Arguments<'_>,
    ) {
        let record = RecordBuilder::new()
            .level(level)
            .module_path_static(loc.source.module_path)
            .file_static(loc.source.file)
            .line(Some(loc.line))
            .column(Some(loc.column))
            .key_values(KeyValues::from(kvs))
            .payload(payload)
            .build();
        logger.log(&record);
    }

    #[inline]
    pub fn capture_val<T: LogValue + ?Sized>(v: &T) -> Value<'_> {
        v.log_value()
    }

    pub trait CaptureLiteral {
        fn capture_literal(self) -> Value<'static>;
    }

    #[inline]
    pub fn capture_literal<T: CaptureLiteral>(v: T) -> Value<'static> {
        v.capture_literal()
    }

    impl CaptureLiteral for &'static str {
        fn capture_literal(self) -> Value<'static> {
            Value::static_str(self)
        }
    }

    impl<const N: usize> CaptureLiteral for &'static [u8; N] {
        fn capture_literal(self) -> Value<'static> {
            Value::bytes(self.as_slice())
        }
    }

    macro_rules! impl_scalar_literal {
        ($ctor:ident, $($ty:ty),+) => {
            $(impl CaptureLiteral for $ty {
                fn capture_literal(self) -> Value<'static> {
                    Value::$ctor(self as _)
                }
            })+
        };
    }

    impl_scalar_literal!(bool, bool);
    impl_scalar_literal!(char, char);
    impl_scalar_literal!(i64, i8, i16, i32, i64, isize);
    impl_scalar_literal!(i128, i128);
    impl_scalar_literal!(u64, u8, u16, u32, u64, usize);
    impl_scalar_literal!(u128, u128);
    impl_scalar_literal!(f64, f32, f64);
}

#[doc(hidden)]
#[macro_export]
macro_rules! __log_impl {
    (@entry $logger:expr, $level:expr, [$($kv:tt)*], $($arg:tt)+) => {{
        let __logforth_logger: &$crate::Logger = &($logger);
        let __logforth_level: $crate::record::Level = $level;
        if __logforth_logger.enabled(__logforth_level) {
            $crate::__private::log(
                __logforth_logger,
                __logforth_level,
                {
                    const SOURCE: $crate::__private::SourceFile =
                        $crate::__private::SourceFile::new(
                            ::core::module_path!(),
                            ::core::file!(),
                        );
                    static LOC: $crate::__private::Location =
                        $crate::__private::Location::new(
                            &SOURCE,
                            ::core::line!(),
                            ::core::column!(),
                        );
                    &LOC
                },
                $crate::__log_impl!(@kvs [] [$($kv)*]),
                ::core::format_args!($($arg)+),
            );
        }
    }};
    (@kvs [$($out:tt)*] []) => { &[$($out)*] };
    (@kvs [$($out:tt)*] [$key:literal = $val:literal, $($rest:tt)+]) => {
        $crate::__log_impl!(@kvs [$($out)* ($crate::kv::Key::new($key), $crate::__private::capture_literal($val)),] [$($rest)+])
    };
    (@kvs [$($out:tt)*] [$key:literal = $val:literal $(,)?]) => {
        $crate::__log_impl!(@kvs [$($out)* ($crate::kv::Key::new($key), $crate::__private::capture_literal($val)),] [])
    };
    (@kvs [$($out:tt)*] [$key:literal = $val:expr, $($rest:tt)+]) => {
        $crate::__log_impl!(@kvs [$($out)* ($crate::kv::Key::new($key), $crate::__private::capture_val(&($val))),] [$($rest)+])
    };
    (@kvs [$($out:tt)*] [$key:literal = $val:expr $(,)?]) => {
        $crate::__log_impl!(@kvs [$($out)* ($crate::kv::Key::new($key), $crate::__private::capture_val(&($val))),] [])
    };
}

/// Logs a record at the specified [`Level`](crate::record::Level) to a [`Logger`](crate::Logger).
///
/// Supports three call forms:
/// - `log!(logger, level, "format {}", arg)` for a formatted message;
/// - `log!(logger, level, ["key" = value, ...], "format {}", arg)` for structured fields plus a
///   formatted message;
/// - `log!(logger, level, ["key" = value, ...])` for structured fields with an empty message body.
///
/// `$logger` (any [`Logger`](crate::Logger) or reference/smart pointer dereferencing to one) and
/// `$level` are evaluated once; structured fields and format arguments are evaluated at most once
/// and only when enabled. Structured field keys must be string literals, and field values borrow
/// in place without moving non-`Copy` locals. Inline string literal values retain their
/// [`ValueView::StaticStr`](crate::kv::ValueView::StaticStr) provenance and need no heap
/// allocation for the string when the record is snapshotted.
///
/// # Examples
///
/// ```
/// use logforth_core::Logger;
/// use logforth_core::kv;
/// use logforth_core::record::Level;
///
/// let logger = Logger::noop();
/// let addr = "127.0.0.1:8080";
/// let err = std::io::Error::other("timeout");
///
/// logforth_core::log!(logger, Level::Info, "listening on {addr}");
/// logforth_core::log!(
///     logger,
///     Level::Info2,
///     ["port" = 8080, "tls" = true],
///     "server started"
/// );
/// logforth_core::log!(logger, Level::Warn, ["error" = kv::display(&err)]);
/// ```
#[macro_export]
macro_rules! log {
    ($logger:expr, $level:expr, [$($kv:tt)*] $(,)?) => {
        $crate::__log_impl!(@entry $logger, $level, [$($kv)*], "")
    };
    ($logger:expr, $level:expr, [$($kv:tt)*], $($arg:tt)+) => {
        $crate::__log_impl!(@entry $logger, $level, [$($kv)*], $($arg)+)
    };
    ($logger:expr, $level:expr, $($arg:tt)+) => {
        $crate::__log_impl!(@entry $logger, $level, [], $($arg)+)
    };
}

/// Logs a record at [`Level::Trace`](crate::record::Level::Trace) to a [`Logger`](crate::Logger).
///
/// # Examples
///
/// ```
/// use logforth_core::Logger;
///
/// let logger = Logger::noop();
/// logforth_core::trace!(logger, ["step" = "poll"], "polling socket");
/// ```
#[macro_export]
macro_rules! trace {
    ($logger:expr, $($rest:tt)+) => {
        $crate::log!($logger, $crate::record::Level::Trace, $($rest)+)
    };
}

/// Logs a record at [`Level::Debug`](crate::record::Level::Debug) to a [`Logger`](crate::Logger).
///
/// # Examples
///
/// ```
/// use logforth_core::Logger;
///
/// let logger = Logger::noop();
/// logforth_core::debug!(logger, ["attempt" = 1], "connecting to peer");
/// ```
#[macro_export]
macro_rules! debug {
    ($logger:expr, $($rest:tt)+) => {
        $crate::log!($logger, $crate::record::Level::Debug, $($rest)+)
    };
}

/// Logs a record at [`Level::Info`](crate::record::Level::Info) to a [`Logger`](crate::Logger).
///
/// # Examples
///
/// ```
/// use logforth_core::Logger;
///
/// let logger = Logger::noop();
/// logforth_core::info!(logger, ["port" = 8080, "tls" = true], "server started");
/// ```
#[macro_export]
macro_rules! info {
    ($logger:expr, $($rest:tt)+) => {
        $crate::log!($logger, $crate::record::Level::Info, $($rest)+)
    };
}

/// Logs a record at [`Level::Warn`](crate::record::Level::Warn) to a [`Logger`](crate::Logger).
///
/// # Examples
///
/// ```
/// use logforth_core::Logger;
///
/// let logger = Logger::noop();
/// logforth_core::warn!(
///     logger,
///     ["queue_len" = 512],
///     "backpressure threshold reached"
/// );
/// ```
#[macro_export]
macro_rules! warn {
    ($logger:expr, $($rest:tt)+) => {
        $crate::log!($logger, $crate::record::Level::Warn, $($rest)+)
    };
}

/// Logs a record at [`Level::Error`](crate::record::Level::Error) to a [`Logger`](crate::Logger).
///
/// # Examples
///
/// ```
/// use logforth_core::Logger;
/// use logforth_core::kv;
///
/// let logger = Logger::noop();
/// let err = std::io::Error::other("connection reset");
/// logforth_core::error!(logger, ["error" = kv::debug(&err)], "request failed");
/// ```
#[macro_export]
macro_rules! error {
    ($logger:expr, $($rest:tt)+) => {
        $crate::log!($logger, $crate::record::Level::Error, $($rest)+)
    };
}

/// Logs a record at [`Level::Fatal`](crate::record::Level::Fatal) to a [`Logger`](crate::Logger).
///
/// `Level::Fatal` records severity metadata only and neither flushes nor terminates the process.
///
/// # Examples
///
/// ```
/// use logforth_core::Logger;
///
/// let logger = Logger::noop();
/// logforth_core::fatal!(
///     logger,
///     ["component" = "storage"],
///     "unrecoverable state corruption"
/// );
/// ```
#[macro_export]
macro_rules! fatal {
    ($logger:expr, $($rest:tt)+) => {
        $crate::log!($logger, $crate::record::Level::Fatal, $($rest)+)
    };
}
