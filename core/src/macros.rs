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
    use crate::kv::LogValue;
    use crate::kv::Value;
    use crate::record::Level;
    use crate::record::Message;
    use crate::record::RecordBuilder;
    pub use crate::str::RefStr;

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

    // Construct the empty field slice after any awaits in the message, since Value is !Sync.
    #[inline(never)]
    pub fn log_message(
        logger: &Logger,
        level: Level,
        loc: &'static Location,
        name: Option<RefStr<'_>>,
        message: Option<fmt::Arguments<'_>>,
    ) {
        log(logger, level, loc, name, &[], message);
    }

    #[inline(never)]
    pub fn log(
        logger: &Logger,
        level: Level,
        loc: &'static Location,
        name: Option<RefStr<'_>>,
        kvs: &[(Key<'_>, Value<'_>)],
        message: Option<fmt::Arguments<'_>>,
    ) {
        let builder = RecordBuilder::now()
            .level(level)
            .module_path_static(loc.source.module_path)
            .file_static(loc.source.file)
            .line(Some(loc.line))
            .column(Some(loc.column))
            .attributes(kvs)
            .message(message.map(Message::from_args));
        let builder = match name {
            Some(RefStr::Static(name)) => builder.event_name_static(name),
            Some(RefStr::Borrowed(name)) => builder.event_name(Some(name)),
            None => builder,
        };
        logger.log(&builder.build());
    }

    #[inline]
    pub fn capture_lit<T: LogValue + ?Sized>(v: &'static T) -> Value<'static> {
        let value = v.log_value();
        if let Some(s) = value.to_str() {
            Value::static_str(s)
        } else {
            value
        }
    }

    #[inline]
    pub fn capture_val<T: LogValue + ?Sized>(v: &T) -> Value<'_> {
        v.log_value()
    }
}

#[doc(hidden)]
#[macro_export]
macro_rules! __log_impl {
    (@capture $lit:literal) => {
        $crate::__private::capture_lit(&($lit))
    };
    (@capture $expr:expr) => {
        $crate::__private::capture_val(&($expr))
    };
    (@call $logger:expr, $level:expr, $loc:expr, $name:expr, [], $message:expr) => {
        $crate::__private::log_message($logger, $level, $loc, $name, $message)
    };
    (@call $logger:expr, $level:expr, $loc:expr, $name:expr, [$($key:literal = $value:expr),* $(,)?], $message:expr) => {
        $crate::__private::log(
            $logger,
            $level,
            $loc,
            $name,
            &[$((
                $crate::kv::Key::new($key),
                $crate::__log_impl!(@capture $value),
            )),*],
            $message,
        )
    };
    (@entry $logger:expr, $level:expr, $name:expr $(,)?) => {
        $crate::__log_impl!(@emit $logger, $level, $name, [], ::core::option::Option::None)
    };
    (@entry $logger:expr, $level:expr, $name:expr, [$($kv:tt)*] $(,)?) => {
        $crate::__log_impl!(@emit $logger, $level, $name, [$($kv)*], ::core::option::Option::None)
    };
    (@entry $logger:expr, $level:expr, $name:expr, [$($kv:tt)*], $($arg:tt)+) => {
        $crate::__log_impl!(@emit $logger, $level, $name, [$($kv)*], ::core::option::Option::Some(::core::format_args!($($arg)+)))
    };
    (@entry $logger:expr, $level:expr, $name:expr, $($arg:tt)+) => {
        $crate::__log_impl!(@entry $logger, $level, $name, [], $($arg)+)
    };
    (@emit $logger:expr, $level:expr, $name:expr, $kv:tt, $message:expr) => {{
        let __logforth_logger: &$crate::Logger = &($logger);
        let __logforth_level: $crate::record::Level = $level;
        if __logforth_logger.level_mask().contains(__logforth_level) {
            $crate::__log_impl!(@call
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
                $name,
                $kv,
                $message
            );
        }
    }};
}

/// Logs a record at the specified [`Level`](crate::record::Level) to a [`Logger`](crate::Logger).
///
/// An optional `name:` and list of key-values precede the formatted message. A name can
/// stand alone. Omitting the message leaves [`Record::message`](crate::record::Record::message)
/// unset (`None`).
///
/// A string literal sets a [static event name](crate::record::Record::event_name_static).
/// Other expressions borrow the name as a string slice. Use
/// [`RecordBuilder::event_name_static`](crate::record::RecordBuilder::event_name_static)
/// to retain static provenance for a named constant. An empty name leaves the event unnamed.
///
/// `$logger` (any [`Logger`](crate::Logger) or reference/smart pointer dereferencing to one) and
/// `$level` are evaluated once. The name, fields, and format arguments are evaluated at most once
/// and only when the logger's level mask includes `$level`. Key-values require string literal keys.
/// String literal values retain their static provenance, and other expressions borrow non-`Copy`
/// locals in place.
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
/// logforth_core::log!(logger, Level::Info, name: "service.ready");
/// logforth_core::log!(
///     logger,
///     Level::Info2,
///     name: "server.started",
///     ["port" = 8080, "tls" = true],
///     "server started"
/// );
/// logforth_core::log!(logger, Level::Info, ["status" = "ready"]);
/// logforth_core::log!(logger, Level::Warn, ["error" = kv::display(&err)]);
/// ```
#[macro_export]
macro_rules! log {
    ($logger:expr, $level:expr, name: $name:literal $(, $($rest:tt)*)?) => {
        $crate::__log_impl!(@entry $logger, $level,
            ::core::option::Option::Some($crate::__private::RefStr::Static($name)) $(, $($rest)*)?)
    };
    ($logger:expr, $level:expr, name: $name:expr $(, $($rest:tt)*)?) => {
        $crate::__log_impl!(@entry $logger, $level,
            ::core::option::Option::Some($crate::__private::RefStr::Borrowed(&($name))) $(, $($rest)*)?)
    };
    ($logger:expr, $level:expr, $($arg:tt)+) => {
        $crate::__log_impl!(@entry $logger, $level, ::core::option::Option::None, $($arg)+)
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
/// logforth_core::info!(logger, name: "server.started", ["port" = 8080, "tls" = true], "server started");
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
