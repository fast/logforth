# Logforth Task-Local Context

`logforth-context-task-local` provides [`TaskLocalContext`](https://docs.rs/logforth-context-task-local/0.1.0/logforth_context_task_local/struct.TaskLocalContext.html), [`FutureExt`](https://docs.rs/logforth-context-task-local/0.1.0/logforth_context_task_local/trait.FutureExt.html), and [`TaskLocalFuture`](https://docs.rs/logforth-context-task-local/0.1.0/logforth_context_task_local/struct.TaskLocalFuture.html) for attaching runtime-agnostic task-local key-value context to `Future`s in Logforth pipelines.

Most applications can enable this crate through the [`logforth`](https://crates.io/crates/logforth) facade crate with the `context-task-local` feature. Depend on `logforth-context-task-local` directly when composing split `logforth-*` crates onto `logforth-core`.

## Quick start

```shell
cargo add logforth-core logforth-context-task-local
```

```rust
use logforth_context_task_local::FutureExt;
use logforth_context_task_local::TaskLocalContext;
use logforth_core::LoggerBuilder;
use logforth_core::append::Stderr;

async fn handle_request(logger: &logforth_core::Logger) {
    logforth_core::info!(logger, "handling request");
}

async fn run() {
    let logger = LoggerBuilder::new()
        .context(TaskLocalContext::new())
        .append(Stderr::new())
        .build();

    handle_request(&logger)
        .with_task_local_context([("request_id", "req-42")])
        .await;
}
```

## Behavior and guarantees

- **Runtime-agnostic scoping**: `FutureExt::with_task_local_context` wraps any `core::future::Future` in a [`TaskLocalFuture`](https://docs.rs/logforth-context-task-local/0.1.0/logforth_context_task_local/struct.TaskLocalFuture.html) whose entries are visible during each poll of the wrapped future. Context follows the dynamic `Future::poll` stack on the current thread: independent tasks polled sequentially on that thread have isolated contexts, whereas an unrelated task synchronously polled inside an active poll on a reentrant executor inherits the enclosing poll's context.
- **Typed values and shadowing**: Values keep their types. Nested `with_task_local_context` scopes shadow outer entries for the same key and restore them when the inner future finishes; duplicate keys within a single scope resolve with last-entry-wins precedence.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-context-task-local/0.1.0/logforth_context_task_local/)
- [Logforth facade crate](https://docs.rs/logforth/0.32.0/logforth/)

## License

Licensed under the Apache License, Version 2.0.
