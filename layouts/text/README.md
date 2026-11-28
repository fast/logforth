# Logforth Text Layout

`logforth-layout-text` provides [`TextLayout`](https://docs.rs/logforth-layout-text/latest/logforth_layout_text/struct.TextLayout.html), implementing `logforth_core::Layout` as single-line human-readable text with timezone-aware [`jiff`](https://crates.io/crates/jiff) timestamps and zero-allocation [`anstyle`](https://crates.io/crates/anstyle) ANSI severity coloring.

Most applications can enable this crate through the [`logforth`](https://crates.io/crates/logforth) facade crate with the `layout-text` feature (included in `starter-log`). Depend on `logforth-layout-text` directly when composing split `logforth-*` crates onto `logforth-core`.

## Quick start

```shell
cargo add logforth-core logforth-layout-text
```

```rust
use logforth_core::LoggerBuilder;
use logforth_core::append::Stderr;
use logforth_layout_text::TextLayout;

let logger = LoggerBuilder::new()
    .dispatch(|d| d.append(Stderr::new().with_layout(TextLayout::new().utc())))
    .build();

logforth_core::info!(logger, ["port" = 8080], "server listening");
```

## Output format and options

By default, `TextLayout` renders an RFC 3339 timestamp with microsecond precision and timezone offset, a right-aligned 6-character severity name, the module path, the source filename and line number, the message payload, and any structured key-value and diagnostic entries:

```text
2024-08-11T22:44:57.172105+08:00  ERROR app::http: server.rs:51 request failed status=500
2024-08-11T22:44:57.172219+08:00   WARN app::http: server.rs:52 slow upstream latency_ms=850
2024-08-11T22:44:57.172276+08:00   INFO app::http: server.rs:53 server listening port=8080
```

| Method                               | Effect                                                                              |
| :----------------------------------- | :---------------------------------------------------------------------------------- |
| `timezone(tz)`                       | Sets the [`TimeZone`] for numeric `+HH:MM` offsets (default: `TimeZone::system()`). |
| `utc()`                              | Formats timestamps in UTC with the `Z` suffix instead of a numeric offset.          |
| `timestamp_precision(p)`             | Sets subsecond [`TimestampPrecision`] (`Seconds`, `Millis`, `Micros`, or `Nanos`).  |
| `no_timestamp()`                     | Omits the timestamp segment from formatted records.                                 |
| `fatal_color(c)` .. `trace_color(c)` | Customizes the foreground [`Color`] for all 4 levels in that severity band.         |
| `no_color()`                         | Disables ANSI coloring (recommended when formatting into files or pipes).           |
| `no_module_path()`                   | Omits the `{module_path}:` segment from formatted records.                          |
| `no_file()`                          | Omits the `{filename}:{line}` segment from formatted records.                       |

`anstyle` and `jiff` are re-exported at `logforth_layout_text::anstyle` and `logforth_layout_text::jiff` so callers do not need direct Cargo dependencies to configure [`Color`] or [`TimeZone`]. By default, `TextLayout` emits ANSI colors deterministically; pass `no_color()` when targeting file sinks or non-terminal streams (for example, `if !std::io::stderr().is_terminal() { layout = layout.no_color(); }`).

[`Color`]: https://docs.rs/anstyle/latest/anstyle/enum.Color.html
[`TimeZone`]: https://docs.rs/jiff/latest/jiff/tz/struct.TimeZone.html
[`TimestampPrecision`]: https://docs.rs/logforth-layout-text/latest/logforth_layout_text/enum.TimestampPrecision.html

## Documentation

- [Rust API documentation](https://docs.rs/logforth-layout-text)
- [Logforth facade crate](https://docs.rs/logforth)

## License

Licensed under the Apache License, Version 2.0.
