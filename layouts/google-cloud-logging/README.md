# Logforth Google Cloud Logging Layout

`logforth-layout-google-cloud-logging` provides [`GoogleCloudLoggingLayout`](https://docs.rs/logforth-layout-google-cloud-logging/0.5.0/logforth_layout_google_cloud_logging/struct.GoogleCloudLoggingLayout.html), implementing `logforth_core::Layout` as single-line JSON objects tailored for [Google Cloud Structured Logging](https://cloud.google.com/logging/docs/structured-logging).

Most applications can enable this crate through the [`logforth`](https://crates.io/crates/logforth) facade crate with the `layout-google-cloud-logging` feature. Depend on `logforth-layout-google-cloud-logging` directly when composing split `logforth-*` crates onto `logforth-core`.

## Quick start

```shell
cargo add logforth-core logforth-layout-google-cloud-logging
```

```rust
use logforth_core::LoggerBuilder;
use logforth_core::append::Stdout;
use logforth_layout_google_cloud_logging::GoogleCloudLoggingLayout;

let layout = GoogleCloudLoggingLayout::new()
    .trace_project_id("my-gcp-project")
    .label_keys(["env"]);

let logger = LoggerBuilder::new()
    .dispatch(|d| d.append(Stdout::new().with_layout(layout)))
    .build();

logforth_core::info!(logger, ["env" = "prod", "port" = 8080], "server listening");
```

## Output format and options

Each record is serialized as a single-line JSON object containing Google Cloud's special top-level fields alongside flattened `jsonPayload` entries:

```json
{"port":8080,"severity":"INFO","timestamp":"2025-04-02T10:34:33.225602Z","message":"server listening","logging.googleapis.com/labels":{"env":"prod"},"logging.googleapis.com/sourceLocation":{"file":"src/main.rs","line":14,"function":"app"}}
```

| Method                   | Effect                                                                                                                                                                                    |
| :----------------------- | :---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `trace_project_id(proj)` | Extracts `Diagnostic` `trace_id` (32-digit non-zero hex), optional `span_id` (16-digit non-zero hex), and boolean `sampled` into `logging.googleapis.com/{trace,spanId,trace_sampled}`.   |
| `label_keys(keys)`       | Routes matching structured keys into `logging.googleapis.com/labels` (formatted as JSON strings) instead of flattening them into the top-level `jsonPayload`.                             |

### Severity mapping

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

When `Record::logger_name()` is set, it is emitted as `"logger"` (or routed to `logging.googleapis.com/labels` when `"logger"` is listed in `label_keys`). Explicit record key-values override colliding diagnostic entries, and both override the default `"logger"` field. Because unselected payload fields are flattened into the top-level JSON object, avoid reusing Google Cloud special keys such as `severity`, `timestamp`, `message`, or `logging.googleapis.com/*` for application payload fields.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-layout-google-cloud-logging/0.5.0/logforth_layout_google_cloud_logging/)
- [Logforth facade crate](https://docs.rs/logforth/0.31.0/logforth/)

## License

Licensed under the Apache License, Version 2.0.
