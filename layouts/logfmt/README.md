# Logforth Logfmt Layout

`logforth-layout-logfmt` provides [`LogfmtLayout`](https://docs.rs/logforth-layout-logfmt/0.5.0/logforth_layout_logfmt/struct.LogfmtLayout.html), implementing `logforth_core::Layout` in the single-line [`logfmt`](https://brandur.org/logfmt) (`key=value`) format with timezone-aware [`jiff`](https://crates.io/crates/jiff) timestamps.

`logfmt` originated in Heroku's structured operational logging conventions (named and documented by Brandur Leach in [*logfmt*](https://brandur.org/logfmt) and formalized by [`kr/logfmt`](https://github.com/kr/logfmt) and [`go-logfmt/logfmt`](https://github.com/go-logfmt/logfmt)) to balance human readability with machine parsing.

Most applications can enable this crate through the [`logforth`](https://crates.io/crates/logforth) facade crate with the `layout-logfmt` feature. Depend on `logforth-layout-logfmt` directly when composing split `logforth-*` crates onto `logforth-core`, or use [`logforth-logfmt`](https://crates.io/crates/logforth-logfmt) directly for standalone `logfmt` encoding and decoding without `logforth-core`.

## Quick start

```shell
cargo add logforth-core logforth-layout-logfmt
```

```rust
use logforth_core::LoggerBuilder;
use logforth_core::append::Stderr;
use logforth_layout_logfmt::LogfmtLayout;

let logger = LoggerBuilder::new()
    .dispatch(|d| d.append(Stderr::new().with_layout(LogfmtLayout::new().utc())))
    .build();

logforth_core::info!(logger, ["port" = 8080], "server listening");
```

## Output format and options

By default, `LogfmtLayout` renders space-separated `key=value` pairs containing an RFC 3339 `timestamp` with microsecond precision and timezone offset, `level`, `module` (when set), `position` (`{filename}:{line}:{column}` when column is set or `{filename}:{line}` otherwise, omitted when filename is unset), `message`, and any structured key-value and diagnostic entries:

```text
timestamp=2025-03-31T21:04:28.991239+08:00 level=INFO module=app::http position=server.rs:53:5 message="server listening" port=8080
```

| Method         | Effect                                                                              |
| :------------- | :---------------------------------------------------------------------------------- |
| `precision(p)` | Sets fractional-second digits (`0`..=`9`, default: `6` for microseconds).           |
| `timezone(tz)` | Sets the [`TimeZone`] for numeric `+HH:MM` offsets (default: `TimeZone::system()`). |
| `utc()`        | Formats timestamps in UTC with the `Z` suffix instead of a numeric offset.          |

`jiff` is re-exported at `logforth_layout_logfmt::jiff` so callers do not need a direct Cargo dependency to configure [`TimeZone`].

[`TimeZone`]: https://docs.rs/jiff/1.0.2/jiff/tz/struct.TimeZone.html

## Documentation

- [Rust API documentation](https://docs.rs/logforth-layout-logfmt/0.5.0/logforth_layout_logfmt/)
- [Logforth facade crate](https://docs.rs/logforth/0.31.0/logforth/)

## License

Licensed under the Apache License, Version 2.0.
