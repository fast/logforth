# Logforth Logfmt Layout

`logforth-layout-logfmt` provides [`LogfmtLayout`](https://docs.rs/logforth-layout-logfmt/0.8.0/logforth_layout_logfmt/struct.LogfmtLayout.html), implementing `Layout` in the single-line [`logfmt`](https://brandur.org/logfmt) (`key=value`) format with timezone-aware [`jiff`](https://crates.io/crates/jiff) timestamps.

Most applications can enable this crate through the [`logforth`](https://crates.io/crates/logforth) facade crate with the `layout-logfmt` feature. Depend on `logforth-layout-logfmt` directly when composing split `logforth-*` crates onto `logforth-core`, or use [`logforth-logfmt`](https://crates.io/crates/logforth-logfmt) directly for standalone `logfmt` encoding and decoding without `logforth-core`.

## Quick start

```shell
cargo add logforth-core logforth-layout-logfmt
```

```rust
use logforth_core::LoggerBuilder;
use logforth_core::append::Stderr;
use logforth_core::kv::Key;
use logforth_core::kv::Value;
use logforth_core::record::Level;
use logforth_core::record::Message;
use logforth_core::record::RecordBuilder;
use logforth_layout_logfmt::LogfmtLayout;

fn main() {
    let logger = LoggerBuilder::new()
        .append(Stderr::new().layout(LogfmtLayout::new().utc()))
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

By default, `LogfmtLayout` renders each record as space-separated `key=value` pairs:

- `timestamp`: RFC 3339 timestamp with microsecond precision and timezone offset.
- `level`: Severity name (`TRACE`..=`FATAL4`).
- `module`: Module path, omitted when unset.
- `position`: `{filename}:{line}:{column}`, omitted when filename is unset; unset line or column numbers default to `0`.
- `message`: Formatted message (omitted when unset), followed by active context and structured key-value entries.

```text
timestamp=2025-03-31T21:04:28.991239+08:00 level=INFO module=app::http position=server.rs:53:5 message="server listening" port=8080
```

| Method         | Effect                                                                              |
| :------------- | :---------------------------------------------------------------------------------- |
| `precision(p)` | Sets fractional-second digits (`0`..=`9`, default: `6` for microseconds).           |
| `timezone(tz)` | Sets the [`TimeZone`] for numeric `+HH:MM` offsets (default: `TimeZone::system()`). |
| `utc()`        | Formats timestamps in UTC with the `Z` suffix instead of a numeric offset.          |

`jiff` is re-exported at `logforth_layout_logfmt::jiff` so callers do not need a direct Cargo dependency to configure [`TimeZone`].

[`TimeZone`]: https://docs.rs/jiff/1.1.0/jiff/tz/struct.TimeZone.html

## Field order and repeated keys

`LogfmtLayout` writes the built-in fields first, then context entries in visit order, then record attributes in insertion order. It emits every pair. For example, if the context sets `tenant=default` and a record sets `tenant=acme`, the line contains `tenant=default tenant=acme`.

How readers handle repeated keys is implementation-dependent. Field order alone cannot guarantee that a record attribute overrides a context entry.

| Reader                                  | Result for `tenant=default tenant=acme`                      |
| :-------------------------------------- | :----------------------------------------------------------- |
| [Logforth `Decoder`][decoder]           | Yields both pairs in order.                                  |
| [Grafana Loki][loki] (`\| logfmt`)      | Keeps the first extracted value, `default`.                  |
| [Grafana Alloy][alloy] (`stage.logfmt`) | Keeps the last value, `acme`, when mapped to the same field. |
| [Vector VRL][vrl] (`parse_logfmt`)      | Returns an [array][values], `["default", "acme"]`.           |

[decoder]: https://docs.rs/logforth-logfmt/0.2.0/logforth_logfmt/struct.Decoder.html
[loki]: https://grafana.com/docs/loki/latest/query/log_queries/#parser-expression
[alloy]: https://github.com/grafana/alloy/blob/cf7134e1f803181155fea9dd3a640f389f241538/internal/component/loki/process/stages/logfmt.go#L99-L110
[vrl]: https://github.com/vectordotdev/vrl/blob/fef9da4883f016ce9a5fa93d575bfc6eb8130237/src/stdlib/parse_logfmt.rs#L82-L96
[values]: https://vector.dev/docs/reference/vrl/functions/#parse_key_value

Use distinct keys across sources and avoid the built-in names `timestamp`, `level`, `module`, `position`, and `message`. Key encoding removes whitespace, control characters, `=`, and `"`, so even `le vel` collides with `level`. Use a custom `Layout` if your output requires unique keys.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-layout-logfmt/0.8.0/logforth_layout_logfmt/)
- [Logforth facade crate](https://docs.rs/logforth/0.34.0/logforth/)

## License

Licensed under the Apache License, Version 2.0.
