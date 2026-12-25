# Logforth Text Layout

`logforth-layout-text` provides [`TextLayout`](https://docs.rs/logforth-layout-text/0.8.0/logforth_layout_text/struct.TextLayout.html), implementing `Layout` as human-readable text with timezone-aware [`jiff`](https://crates.io/crates/jiff) timestamps and optional [`anstyle`](https://crates.io/crates/anstyle) ANSI severity coloring.

Most applications can enable this crate through the [`logforth`](https://crates.io/crates/logforth) facade crate with the `layout-text` feature (included in `starter-log`). Depend on `logforth-layout-text` directly when composing split `logforth-*` crates onto `logforth-core`.

## Quick start

```shell
cargo add logforth-core logforth-layout-text
```

```rust
use logforth_core::LoggerBuilder;
use logforth_core::append::Stderr;
use logforth_core::kv::Key;
use logforth_core::kv::Value;
use logforth_core::record::Level;
use logforth_core::record::Message;
use logforth_core::record::RecordBuilder;
use logforth_layout_text::TextLayout;
use logforth_layout_text::color;

fn main() {
    let logger = LoggerBuilder::new()
        .append(Stderr::new().layout(TextLayout::new().color(color::stderr()).utc()))
        .build();

    let attrs = [(Key::new("port"), Value::u64(8080))];
    let record = RecordBuilder::now()
        .level(Level::Info)
        .attributes(&attrs)
        .message(Message::new("server listening"))
        .build();
    logger.log(&record);
}
```

## Output format and options

By default, `TextLayout` renders an RFC 3339 timestamp with microsecond precision and timezone offset, a right-aligned 6-character severity name, the module path, the `filename:line:column` source location, the formatted message, and any structured key-value and context entries. Unset line or column numbers default to `0`:

```text
2024-08-11T22:44:57.172105+08:00  ERROR app::http: server.rs:51:5 request failed status=500
2024-08-11T22:44:57.172219+08:00   WARN app::http: server.rs:52:5 slow upstream latency_ms=850
2024-08-11T22:44:57.172276+08:00   INFO app::http: server.rs:53:5 server listening port=8080
```

| Method                               | Effect                                                                              |
| :----------------------------------- | :---------------------------------------------------------------------------------- |
| `fatal_color(c)` .. `trace_color(c)` | Customizes the foreground [`Color`] for all 4 levels in that severity band.         |
| `color(enabled)`                     | Enables or disables ANSI coloring of the severity label (default: `false`).         |
| `no_module_path()`                   | Omits the `{module_path}:` segment from formatted records.                          |
| `no_file()`                          | Omits the `{filename}:{line}:{column}` segment from formatted records.              |
| `no_timestamp()`                     | Omits the timestamp segment from formatted records.                                 |
| `precision(p)`                       | Sets fractional-second digits (`0`..=`9`, default: `6` for microseconds).           |
| `timezone(tz)`                       | Sets the [`TimeZone`] for numeric `+HH:MM` offsets (default: `TimeZone::system()`). |
| `utc()`                              | Formats timestamps in UTC with the `Z` suffix instead of a numeric offset.          |

`anstyle` and `jiff` are re-exported at `logforth_layout_text::anstyle` and `logforth_layout_text::jiff` so callers do not need direct Cargo dependencies to configure [`Color`] or [`TimeZone`]. By default, `TextLayout` omits ANSI escape sequences so file, pipe, and syslog outputs stay clean; pass `color(true)` to enable ANSI severity coloring unconditionally, or pass `color(color::stdout())` / `color(color::stderr())` to resolve coloring from `NO_COLOR`, `CLICOLOR_FORCE`, and terminal detection on the target stream.

[`Color`]: https://docs.rs/anstyle/1.0.15/anstyle/enum.Color.html
[`TimeZone`]: https://docs.rs/jiff/1.1.0/jiff/tz/struct.TimeZone.html

## Documentation

- [Rust API documentation](https://docs.rs/logforth-layout-text/0.8.0/logforth_layout_text/)
- [Logforth facade crate](https://docs.rs/logforth/0.34.0/logforth/)

## License

Licensed under the Apache License, Version 2.0.
