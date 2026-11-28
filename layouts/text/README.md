# Logforth Text Layout

`logforth-layout-text` provides [`TextLayout`](https://docs.rs/logforth-layout-text/latest/logforth_layout_text/struct.TextLayout.html), implementing `logforth_core::Layout` as single-line human-readable text with timezone-aware [`jiff`](https://crates.io/crates/jiff) timestamps and optional [`colored`](https://crates.io/crates/colored) ANSI severity coloring.

Most applications can enable this crate through the [`logforth`](https://crates.io/crates/logforth) facade crate with the `layout-text` feature (included in `starter-log`). Depend on `logforth-layout-text` directly when composing split `logforth-*` crates onto `logforth-core`.

## Quick start

```shell
cargo add logforth-core logforth-layout-text
```

```rust
use logforth_core::LoggerBuilder;
use logforth_core::append::Stderr;
use logforth_layout_text::TextLayout;
use logforth_layout_text::jiff::tz::TimeZone;

let logger = LoggerBuilder::new()
    .dispatch(|d| {
        d.append(Stderr::new().with_layout(TextLayout::new().timezone(TimeZone::UTC)))
    })
    .build();

logforth_core::info!(logger, ["port" = 8080], "server listening");
```

## Output format and options

By default, `TextLayout` renders an ISO 8601 timestamp with microsecond precision and timezone offset, a right-aligned 6-character severity name, the module path, the source filename and line number, the message payload, and any structured key-value and diagnostic entries:

```text
2024-08-11T22:44:57.172105+08:00  ERROR app::http: server.rs:51 request failed status=500
2024-08-11T22:44:57.172219+08:00   WARN app::http: server.rs:52 slow upstream latency_ms=850
2024-08-11T22:44:57.172276+08:00   INFO app::http: server.rs:53 server listening port=8080
```

| Method                               | Effect                                                                      |
| :----------------------------------- | :-------------------------------------------------------------------------- |
| `timezone(tz)`                       | Sets the [`TimeZone`] used for timestamps (default: `TimeZone::system()`).  |
| `timestamp_format(fn)`               | Overrides timestamp formatting with `fn(Timestamp, &TimeZone) -> String`.   |
| `fatal_color(c)` .. `trace_color(c)` | Customizes the foreground [`Color`] for all 4 levels in that severity band. |
| `no_color()`                         | Disables ANSI coloring unconditionally (recommended for log file sinks).    |
| `no_module_path()`                   | Omits the `{module_path}:` segment from formatted records.                  |
| `no_file()`                          | Omits the `{filename}:{line}` segment from formatted records.               |

`colored` and `jiff` are re-exported at `logforth_layout_text::colored` and `logforth_layout_text::jiff` so callers do not need direct Cargo dependencies to configure [`Color`] or [`TimeZone`]. Unless `no_color()` is set, ANSI coloring follows `colored`'s environment and terminal rules (`CLICOLOR_FORCE`, `NO_COLOR`, `CLICOLOR`, `stdout` terminal detection, and `colored::control::set_override`); pass `no_color()` when attaching `TextLayout` to file sinks.

[`Color`]: https://docs.rs/colored/latest/colored/enum.Color.html
[`TimeZone`]: https://docs.rs/jiff/latest/jiff/tz/struct.TimeZone.html

## Documentation

- [Rust API documentation](https://docs.rs/logforth-layout-text)
- [Logforth facade crate](https://docs.rs/logforth)

## License

Licensed under the Apache License, Version 2.0.
