# Logforth Baggage Context

`logforth-context-baggage` implements Logforth's [`Context`](https://docs.rs/logforth-core/0.7.0/logforth_core/context/trait.Context.html) for selected fields from the current [`Baggage`](https://docs.rs/baggage/0.0.1/baggage/struct.Baggage.html). One context reads both synchronous and asynchronous request scopes, even when tracing is disabled.

Enable `context-baggage` on the [`logforth`](https://crates.io/crates/logforth) facade and import `logforth::context::baggage::{Baggage, BaggageContext}`. Use `logforth-context-baggage` directly when composing a pipeline with `logforth-core`.

## Quick start

```shell
cargo add logforth-core logforth-context-baggage
```

```rust
use logforth_context_baggage::Baggage;
use logforth_context_baggage::BaggageContext;
use logforth_core::LoggerBuilder;
use logforth_core::append::Stderr;

fn main() {
    let logger = LoggerBuilder::new()
        .context(BaggageContext::new(&["request_id"]))
        .append(Stderr::new())
        .build();

    let request = Baggage::from([("request_id", "007"), ("route", "west")]);
    request.scope(|| logforth_core::info!(logger, ["attempt" = 2_u64], "retry"));
}
```

## Field selection and scope

`BaggageContext` visits present keys in the configured order. In this example the request ID stays the string `"007"`, `attempt` stays a number, and `route` stays out of the log. Member properties stay with the baggage. Validate remote values before entering a scope and reserve trace identifiers for a trusted trace context.

Use `request.scope_async(future)` to install a snapshot during each poll. Capture `Baggage::current()` before spawning a task and wrap the child future explicitly. Each scope replaces the full snapshot. For typed local fields, use `Logger::with_fields`, `ThreadLocalContext` or `TaskLocalContext`. Give each key a single source because layouts handle collisions differently.

## Documentation

- [Logforth context API](https://docs.rs/logforth-core/0.7.0/logforth_core/context/)
- [Baggage API](https://docs.rs/baggage/0.0.1/baggage/)

## License

Licensed under the Apache License, Version 2.0.
