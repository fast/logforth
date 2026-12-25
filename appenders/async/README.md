# Logforth Async Appender

`logforth-append-async` provides [`Async`](https://docs.rs/logforth-append-async/0.8.0/logforth_append_async/struct.Async.html), [`AsyncGuard`](https://docs.rs/logforth-append-async/0.8.0/logforth_append_async/struct.AsyncGuard.html), and [`AsyncBuilder`](https://docs.rs/logforth-append-async/0.8.0/logforth_append_async/struct.AsyncBuilder.html), a composable background-thread `Append` decorator that decouples caller threads from downstream I/O.

Most applications can enable this crate through the [`logforth`](https://crates.io/crates/logforth) facade crate with the `append-async` feature (exposed under `logforth::append::asynchronous`). Depend on `logforth-append-async` directly when composing split `logforth-*` crates onto `logforth-core`.

## Quick start

```shell
cargo add logforth-core logforth-append-async
```

```rust
use std::num::NonZeroUsize;

use logforth_append_async::AsyncBuilder;
use logforth_core::LoggerBuilder;
use logforth_core::append::Stderr;
use logforth_core::kv::Key;
use logforth_core::kv::Value;
use logforth_core::record::Level;
use logforth_core::record::Message;
use logforth_core::record::RecordBuilder;

fn main() -> Result<(), logforth_core::error::Error> {
    let (async_append, _guard) = AsyncBuilder::new("logforth-async")
        .max_buffered_records(NonZeroUsize::new(1024).unwrap())
        .overflow_drop_incoming()
        .append(Stderr::new())
        .build()?;

    let logger = LoggerBuilder::new()
        .append(async_append)
        .build();

    let attrs = [(Key::new("port"), Value::u64(8080))];
    let record = RecordBuilder::now()
        .level(Level::Info)
        .attributes(&attrs)
        .message(Message::new("server listening"))
        .build();
    logger.log(&record);
    Ok(())
}
```

## Semantics and options

On each `Append::append` call at a level accepted by its inner appenders, `Async` snapshots the record message, structured key-values, and active `Context` entries on the calling thread, then enqueues the owned snapshot onto a single dedicated worker thread that fans records out to matching inner appenders in FIFO order. Disabled levels return `Ok(())` immediately without visiting contexts or enqueueing.

| `AsyncBuilder` method      | Effect                                                                                                                                                    |
| :------------------------- | :-------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `max_buffered_records(n)`  | Limits buffered pending records to `n` (`NonZeroUsize`). When omitted, buffering is unbounded.                                                            |
| `overflow_block()`         | Blocks the calling thread when the record buffer is full until space frees up (default).                                                                  |
| `overflow_drop_incoming()` | Drops incoming log records without error when the record buffer is full; `AsyncGuard::flush` still blocks until all previously buffered records complete. |
| `error_sink(sink)`         | Routes worker-side `Append` errors and caught panics to `sink` (default: `StderrErrorSink`) without terminating the worker thread.                        |
| `append(append)`           | Registers a downstream `Append` driven sequentially on the worker thread; at least one inner appender is required or `build()` returns an `Error`.        |

## Flushing and shutdown

- `Async` is cheaply `Clone`able so multiple channel loggers or pipelines can share one worker queue without wrapping `Async` in an `Arc`.
- `AsyncGuard::flush` blocks until every previously queued record has been processed, even under `overflow_drop_incoming`.
- Bind the guard to a named variable such as `_guard` in `main`. Dropping it closes intake on all clones sharing the worker (subsequent appends at enabled levels return an error) and waits for the worker to drain every accepted record except those shed by `overflow_drop_incoming`, even when `Logger` handles live in `static` items.

The single-worker queue design is adapted from [`spdlog-rs`'s `AsyncPoolSink`](https://docs.rs/spdlog-rs/0.5.3/spdlog/sink/struct.AsyncPoolSink.html), simplified to a single ordered drain thread with synchronous `flush` barriers.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-append-async/0.8.0/logforth_append_async/)
- [Logforth facade crate](https://docs.rs/logforth/0.34.0/logforth/)

## License

Licensed under the Apache License, Version 2.0.
