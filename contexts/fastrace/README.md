# Logforth Fastrace Context

`logforth-context-fastrace` provides [`FastraceContext`](https://docs.rs/logforth-context-fastrace/0.8.0/logforth_context_fastrace/struct.FastraceContext.html), implementing `Context` by reading the active thread-local [`fastrace`](https://crates.io/crates/fastrace) span context.

Most applications can enable this crate through the [`logforth`](https://crates.io/crates/logforth) facade crate with the `context-fastrace` feature. Depend on `logforth-context-fastrace` directly when composing split `logforth-*` crates onto `logforth-core`.

## Quick start

Enable `fastrace`'s `enable` feature in the final application crate so span contexts are collected at runtime. `logforth-context-fastrace` does not enable `fastrace/enable` itself, so binaries can still disable tracing statically:

```shell
cargo add logforth-core logforth-context-fastrace
cargo add fastrace --features enable
```

```rust
use fastrace::Span;
use fastrace::collector::SpanContext;
use logforth_context_fastrace::FastraceContext;
use logforth_core::LoggerBuilder;
use logforth_core::append::Stderr;
use logforth_core::record::Level;
use logforth_core::record::Message;
use logforth_core::record::RecordBuilder;

fn main() {
    let logger = LoggerBuilder::new()
        .context(FastraceContext::new())
        .append(Stderr::new())
        .build();

    let root = Span::root("handle_request", SpanContext::random());
    let _guard = root.set_local_parent();
    let record = RecordBuilder::now()
        .level(Level::Info)
        .message(Message::new("processing request"))
        .build();
    logger.log(&record);
}
```

## Emitted keys

When a local parent span is active on the current thread, `FastraceContext` visits three well-known entries:

| Key             | Value Type | Format / Semantics                                                                    |
| :-------------- | :--------- | :------------------------------------------------------------------------------------ |
| `"trace_id"`    | `str`      | 32-character lowercase zero-padded hexadecimal `TraceId` (`u128`).                    |
| `"span_id"`     | `str`      | 16-character lowercase zero-padded hexadecimal `SpanId` (`u64`).                      |
| `"trace_flags"` | `str`      | 2-character lowercase hexadecimal W3C trace flags (`"01"` when sampled, else `"00"`). |

When no local parent span is active (or when `fastrace/enable` is disabled), zero entries are visited.

## Documentation

- [Rust API documentation](https://docs.rs/logforth-context-fastrace/0.8.0/logforth_context_fastrace/)
- [Logforth facade crate](https://docs.rs/logforth/0.34.0/logforth/)

## License

Licensed under the Apache License, Version 2.0.
