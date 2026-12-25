# Logforth JSON Layout

`logforth-layout-json` provides [`JsonLayout`](https://docs.rs/logforth-layout-json/0.8.0/logforth_layout_json/struct.JsonLayout.html), implementing `Layout` as single-line JSON objects (JSON Lines / NDJSON when paired with a newline-delimited appender) with timezone-aware [`jiff`](https://crates.io/crates/jiff) timestamps.

Most applications can enable this crate through the [`logforth`](https://crates.io/crates/logforth) facade crate with the `layout-json` feature. Depend on `logforth-layout-json` directly when composing split `logforth-*` crates onto `logforth-core`.

## Quick start

```shell
cargo add logforth-core logforth-layout-json
```

```rust
use logforth_core::LoggerBuilder;
use logforth_core::append::Stderr;
use logforth_core::kv::Key;
use logforth_core::kv::Value;
use logforth_core::record::Level;
use logforth_core::record::Message;
use logforth_core::record::RecordBuilder;
use logforth_layout_json::JsonLayout;

fn main() {
    let logger = LoggerBuilder::new()
        .append(Stderr::new().layout(JsonLayout::new().utc()))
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

By default, `JsonLayout` serializes each record as a single-line JSON object:

- `timestamp`: RFC 3339 timestamp with microsecond precision and timezone offset.
- `level`: Severity name (`TRACE`..=`FATAL4`).
- `module_path`, `file`, `line`, `column`: Source metadata fields, each omitted when unset.
- `message`: Formatted message, omitted when unset.
- `attributes`: Structured record key-value pairs, omitted when empty.
- `context`: Structured context entries, omitted when empty.

```json
{"timestamp":"2024-08-11T22:44:57.172246+08:00","level":"INFO","module_path":"app::http","file":"src/server.rs","line":53,"column":5,"message":"server listening","attributes":{"port":8080}}
```

Each object keeps the last occurrence of each key in input order. For example, `x=1, y=2, x=3` produces `{"y":2,"x":3}`. Keys are case-sensitive. The rule applies independently to `attributes`, `context`, and every nested object, including objects in arrays.

Use `JsonLayout::new().allow_duplicate_keys()` to emit all occurrences in order. Check your reader before enabling this option. Readers can disagree on which value to keep or reject the object.

| Method                   | Effect                                                                              |
| :----------------------- | :---------------------------------------------------------------------------------- |
| `precision(p)`           | Sets fractional-second digits (`0`..=`9`, default: `6` for microseconds).           |
| `timezone(tz)`           | Sets the [`TimeZone`] for numeric `+HH:MM` offsets (default: `TimeZone::system()`). |
| `utc()`                  | Formats timestamps in UTC with the `Z` suffix instead of a numeric offset.          |
| `allow_duplicate_keys()` | Emits every occurrence of a key, including in nested objects.                       |

`jiff` is re-exported at `logforth_layout_json::jiff` so callers do not need a direct Cargo dependency to configure [`TimeZone`].

[`TimeZone`]: https://docs.rs/jiff/1.1.0/jiff/tz/struct.TimeZone.html

## Documentation

- [Rust API documentation](https://docs.rs/logforth-layout-json/0.8.0/logforth_layout_json/)
- [Logforth facade crate](https://docs.rs/logforth/0.34.0/logforth/)

## License

Licensed under the Apache License, Version 2.0.
