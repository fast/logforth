# Logforth Fastrace Appender

`logforth-append-fastrace` provides [`FastraceEvent`](https://docs.rs/logforth-append-fastrace/0.6.0/logforth_append_fastrace/struct.FastraceEvent.html), implementing `Append` by attaching log records as timeline events on the active thread-local [`fastrace`](https://crates.io/crates/fastrace) span.

Most applications can enable this crate through the [`logforth`](https://crates.io/crates/logforth) facade crate with the `append-fastrace` feature (exposed under `logforth::append::fastrace`). Depend on `logforth-append-fastrace` directly when composing split `logforth-*` crates onto `logforth-core`.

## Quick start

Enable `fastrace`'s `enable` feature in the final application binary so spans and events are collected at runtime. `logforth-append-fastrace` does not enable `fastrace/enable` itself so tracing can be statically disabled by the binary:

```shell
cargo add logforth-core logforth-append-fastrace
cargo add fastrace --features enable
```

```rust
use fastrace::Span;
use fastrace::collector::Config;
use fastrace::collector::ConsoleReporter;
use fastrace::collector::SpanContext;
use logforth_append_fastrace::FastraceEvent;
use logforth_core::LoggerBuilder;

fastrace::set_reporter(ConsoleReporter, Config::default());

let logger = LoggerBuilder::new()
    .append(FastraceEvent::new())
    .build();

{
    let root = Span::root("handle_request", SpanContext::random());
    let _guard = root.set_local_parent();
    logforth_core::info!(logger, ["user_id" = 42u64], "request completed");
}

fastrace::flush();
```

## Event mapping and composition

When `SpanContext::current_local_parent()` returns a sampled span context (`sampled == true`) on the calling thread, `FastraceEvent` records a `fastrace::Event` on the active local span:

| `EventRecord` field | Value                                                                                                                                                                                             |
| :------------------ | :------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `name`              | Extracted from a non-empty string `"event_name"` key in `Record::key_values()` when present, otherwise formatted `Record::payload()`.                                                             |
| `timestamp_unix_ns` | Recorded natively by `fastrace` when the event is added to the span.                                                                                                                              |
| `properties`        | `("level", record.level().name())`, optional `("message", ...)` when `"event_name"` was extracted with a non-empty payload, then remaining `Record::key_values()` and active `Diagnostic` fields. |

Otherwise (no sampled local parent span, or `fastrace/enable` off), the record is skipped.

Operational notes:

- **Scope `FastraceDiagnostic` to stream appenders**: Attach `FastraceEvent` directly to the pipeline (or wrap it with `append::Filtered`) to record logs as span events inside traces, and wrap stream/file sinks (such as `Stderr` or `File`) with `append::WithDiagnostic` and [`logforth-diagnostic-fastrace`](https://crates.io/crates/logforth-diagnostic-fastrace) (`FastraceDiagnostic`) so log lines carry `trace_id` and `span_id` without duplicating those IDs onto the span events themselves.
- **Keep `FastraceEvent` on the caller thread**: Do not wrap `FastraceEvent` inside [`logforth-append-async`](https://crates.io/crates/logforth-append-async); `LocalSpan::add_event` inspects the calling thread's local span stack, which is unavailable on a background worker thread.
- **Flush traces before exit**: Call `fastrace::flush()` at process shutdown so completed span records are delivered to the active `fastrace` reporter.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-append-fastrace/0.6.0/logforth_append_fastrace/)
- [Logforth facade crate](https://docs.rs/logforth/0.32.0/logforth/)

## License

Licensed under the Apache License, Version 2.0.
