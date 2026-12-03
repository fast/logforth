# Logforth Async Appender

`logforth-append-async` provides [`Async`](https://docs.rs/logforth-append-async/0.5.0/logforth_append_async/struct.Async.html), [`AsyncGuard`](https://docs.rs/logforth-append-async/0.5.0/logforth_append_async/struct.AsyncGuard.html), and [`AsyncBuilder`](https://docs.rs/logforth-append-async/0.5.0/logforth_append_async/struct.AsyncBuilder.html), a composable background-thread `logforth_core::Append` decorator that decouples caller threads from downstream I/O.

Most applications can enable this crate through the [`logforth`](https://crates.io/crates/logforth) facade crate with the `append-async` feature (exposed as `logforth::append::{Async, AsyncGuard}` and `logforth::append::asynchronous::AsyncBuilder`). Depend on `logforth-append-async` directly when composing split `logforth-*` crates onto `logforth-core`.

## Quick start

```shell
cargo add logforth-core logforth-append-async
```

```rust
use std::num::NonZeroUsize;

use logforth_append_async::AsyncBuilder;
use logforth_core::LoggerBuilder;
use logforth_core::append::Stderr;

fn main() -> Result<(), logforth_core::Error> {
    let (async_append, _guard) = AsyncBuilder::new("logforth-async")
        .max_buffered_records(NonZeroUsize::new(1024).unwrap())
        .overflow_drop_incoming()
        .append(Stderr::new())
        .build()?;

    let logger = LoggerBuilder::new()
        .dispatch(|d| d.append(async_append))
        .build();

    logforth_core::info!(logger, ["port" = 8080], "server listening");
    Ok(())
}
```

## Semantics and options

On each `Append::append` call, `Async` snapshots the record payload, structured key-values, and active `Diagnostic` entries on the calling thread, then enqueues the owned snapshot onto a single dedicated worker thread that fans records out to registered inner appenders in FIFO order.

| `AsyncBuilder` method      | Effect                                                                                                                                        |
| :------------------------- | :-------------------------------------------------------------------------------------------------------------------------------------------- |
| `max_buffered_records(n)`  | Limits buffered pending records to `n` (`NonZeroUsize`). When omitted, buffering is unbounded.                                                |
| `overflow_block()`         | Blocks the calling thread when the record buffer is full until space frees up (default).                                                      |
| `overflow_drop_incoming()` | Drops incoming log records without error when the record buffer is full; `flush` still blocks until all previously buffered records complete. |
| `error_sink(sink)`         | Routes worker-side `Append` errors and caught panics to `sink` (default: `StderrErrorSink`) without terminating the worker thread.            |
| `append(appender)`         | Registers a downstream `Append` driven sequentially on the worker thread (skipping thread creation when no appenders are registered).         |

## Flushing and shutdown

- `Async` is cheaply `Clone`able so multiple dispatch branches or channel loggers can share one worker queue without wrapping `Async` in an `Arc`.
- `AsyncGuard::flush` (and `Append::flush` on `Async`) enqueues a barrier onto the worker queue (blocking even under `overflow_drop_incoming`) and waits until all preceding records have been processed and every inner appender has completed `Append::flush`.
- Dropping `AsyncGuard` signals shutdown, drains all pending records, flushes every inner appender, and joins the worker thread (unless dropped on the worker thread itself), even when `Logger` handles remain alive in `static` items at process exit.

The single-worker queue design is adapted from [`spdlog-rs`'s `AsyncPoolSink`](https://docs.rs/spdlog-rs/0.5.3/spdlog/sink/struct.AsyncPoolSink.html), simplified to a single ordered drain thread with synchronous `flush` barriers.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-append-async/0.5.0/logforth_append_async/)
- [Logforth facade crate](https://docs.rs/logforth/0.31.0/logforth/)

## License

Licensed under the Apache License, Version 2.0.
