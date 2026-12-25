# Logforth Google Cloud Logging Layout

`logforth-layout-google-cloud-logging` provides [`GoogleCloudLoggingLayout`](https://docs.rs/logforth-layout-google-cloud-logging/0.8.0/logforth_layout_google_cloud_logging/struct.GoogleCloudLoggingLayout.html), implementing `Layout` as single-line JSON objects tailored for [Google Cloud Structured Logging](https://cloud.google.com/logging/docs/structured-logging).

Most applications can enable this crate through the [`logforth`](https://crates.io/crates/logforth) facade crate with the `layout-google-cloud-logging` feature. Depend on `logforth-layout-google-cloud-logging` directly when composing split `logforth-*` crates onto `logforth-core`.

## Quick start

```shell
cargo add logforth-core logforth-layout-google-cloud-logging
```

```rust
use logforth_core::LoggerBuilder;
use logforth_core::append::Stdout;
use logforth_core::kv::Key;
use logforth_core::kv::Value;
use logforth_core::record::Level;
use logforth_core::record::Message;
use logforth_core::record::RecordBuilder;
use logforth_layout_google_cloud_logging::GoogleCloudLoggingLayout;

fn main() {
    let layout = GoogleCloudLoggingLayout::new()
        .trace_project_id("my-gcp-project")
        .label_keys(["env"]);

    let logger = LoggerBuilder::new()
        .append(Stdout::new().layout(layout))
        .build();

    let attrs = [
        (Key::new("env"), Value::static_str("prod")),
        (Key::new("port"), Value::u64(8080)),
    ];
    let record = RecordBuilder::now()
        .level(Level::Info)
        .attributes(&attrs)
        .message(Message::new("server listening"))
        .build();
    logger.log(&record);
}
```

## Output format and options

Each record is serialized as a single-line JSON object containing Google Cloud's special top-level fields alongside flattened `jsonPayload` entries:

```json
{"port":8080,"severity":"INFO","timestamp":"2025-04-02T10:34:33.225602Z","message":"server listening","logging.googleapis.com/labels":{"env":"prod"},"logging.googleapis.com/sourceLocation":{"file":"src/main.rs","line":14,"function":"app"}}
```

| Method                   | Effect                                                                                                                                                                                                            |
| :----------------------- | :---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `trace_project_id(proj)` | Extracts non-zero 32-digit hex `trace_id`, optional non-zero 16-digit hex `span_id`, and optional 2-digit hex `trace_flags` (bit 0) from `Context` into `logging.googleapis.com/{trace,spanId,trace_sampled}`.    |
| `label_keys(keys)`       | Routes matching structured keys into `logging.googleapis.com/labels` as JSON strings instead of flattening them into the top-level `jsonPayload`.                                                                 |

Logforth's 24 OpenTelemetry-aligned `Level` variants map to canonical Google Cloud `LogSeverity` strings:

| Logforth `Level` (`1..=24`)    | Google Cloud `severity` |
| :----------------------------- | :---------------------- |
| `Trace`..=`Debug4` (`1..=8`)   | `DEBUG`                 |
| `Info`, `Info2` (`9..=10`)     | `INFO`                  |
| `Info3`, `Info4` (`11..=12`)   | `NOTICE`                |
| `Warn`..=`Warn4` (`13..=16`)   | `WARNING`               |
| `Error`..=`Error4` (`17..=20`) | `ERROR`                 |
| `Fatal`, `Fatal2` (`21..=22`)  | `CRITICAL`              |
| `Fatal3` (`23`)                | `ALERT`                 |
| `Fatal4` (`24`)                | `EMERGENCY`             |

## Field precedence

Each JSON object has unique keys. Payload fields and labels each keep the last value for a key and are sorted by key. Record attributes take precedence over context entries.

Metadata emitted by the layout takes precedence over matching top-level fields. For example, `severity` always comes from the record level. Use `label_keys(["severity"])` to keep an application value under `logging.googleapis.com/labels`. A supplied `logging.googleapis.com/trace` passes through unless the layout generates a trace for that record.

Nested objects keep the last occurrence of each key in its original position. This applies independently to each object in an array. Array elements keep their order and multiplicity.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-layout-google-cloud-logging/0.8.0/logforth_layout_google_cloud_logging/)
- [Logforth facade crate](https://docs.rs/logforth/0.34.0/logforth/)

## License

Licensed under the Apache License, Version 2.0.
