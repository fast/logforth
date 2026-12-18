# Architectural Design Guidelines

This document states the workspace-wide architectural direction, pipeline invariants, and cross-crate conventions for Logforth. Concrete type signatures, crate-specific behavior, and runnable examples live in each crate's API documentation (`//!` and `///`) and self-contained `<crate>/README.md` files; repository workflows and style conventions live in [AGENTS.md](AGENTS.md).

## Scope and Crate Versioning

- `logforth-core` carries zero mandatory third-party dependencies so stabilizing `logforth-core 1.0` freezes the core pipeline, structured event model, and extension traits without coupling SemVer stability to external SDKs.
- The `logforth` umbrella facade and peripheral appenders, layouts, filters, contexts, and ecosystem bridges evolve on independent `0.x` tracks so external integrations (`opentelemetry`, `jiff`, `fastrace`, `log`, and system daemons) can upgrade at their own pace.
- Standalone crates under `libs/*` do not depend on `logforth-core` so external Rust projects can adopt them independently while peripheral `logforth-*` crates reuse the same implementations.

## Pipeline Topology and Composition

Logforth separates three concerns into distinct primitives:

| Dimension          | Question Answered                                             | Representation in Logforth                                                               |
| :----------------- | :------------------------------------------------------------ | :--------------------------------------------------------------------------------------- |
| Source / routing   | Where in the source tree or routing hierarchy was it emitted? | Compile-time `module_path` (or bridged routing path), `file`, `line`, and `column`       |
| Channel (`Logger`) | Which reliability, schema, and lifecycle stream owns it?      | Explicit `Logger` handles and derived context handles sharing an immutable pipeline      |
| Fan-out (`Append`) | Which output slices and destinations receive this stream?     | Ordered `Append` appenders and combinators (`Filtered`, `WithContext`, `Async`) in a DAG |

- `Logger` is a single-word `Clone` handle over a shared immutable pipeline, with no ambient global singleton in `logforth-core`. Applications expose process-wide channels through explicit statics or dependency injection, derive lightweight context-bound handles via `Logger::with_fields` and `Logger::with_context` (sharing the underlying pipeline without duplicating appenders), and libraries accepting an optional logger default to a zero-allocation `Logger::noop()`.
- All five extension points (`Filter`, `Context`, `Layout`, `Append`, and `ErrorSink`) are open object-safe traits paired with concrete types rather than closed enums or ad-hoc callbacks, forwarding owned and shared pointers (`Box<T>`, `Arc<T>`, and `&'static T`) so loggers and appender combinators compose as a directed acyclic graph. `Context` omits a `'static` supertrait bound so decorators (`WithContext`, derived handles) can chain stack-borrowed per-call context without allocation, enforcing `'static` only when registering long-lived contexts on `LoggerBuilder`, `Logger::with_context`, or `WithContext`.
- `Append` consumes structured records and contexts directly so protocol-native appenders encode typed fields without intermediate text serialization, whereas byte-stream appenders compose a `Layout` internally. `Layout` appends formatted bytes into reusable caller-supplied buffers without modifying prior contents or adding record framing (such as trailing newlines, which belong to the owning `Append`).
- Configuration placement follows pipeline role: `LoggerBuilder` configures pipeline-wide admission filters, contexts, ordered appenders, and the pipeline `ErrorSink` (returning `Logger::noop()` when no appenders are registered); per-output filtering and contexts compose directly on the consumer DAG via `append::Filtered` and `append::WithContext`; and out-of-band executors such as `Async` manage their own worker `ErrorSink`.

## Filtering and Fast-Path Pruning

- Severity levels align 1-to-1 with the 24 OpenTelemetry severity numbers (`1..=24`), fitting in a compact `u8` with niche space and enabling single-register 24-bit `LevelMask` bitsets.
- Filter chains evaluate a tri-state outcome in registration order at both the pipeline boundary and inside `append::Filtered`: `Reject` drops the record from the current chain, `Accept` short-circuits remaining filters in the current chain to support context-driven dynamic promotion ahead of downstream thresholds, and `Neutral` passes control onward (accepting the record if all filters finish `Neutral`).
- Each `Filter` reports its `LevelHint` per level (`MayAccept` / `MayDefer` / `AlwaysReject`) at build time and each `Append` reports its accepted `LevelMask` (`LevelMask::ALL` by default, narrowed by `Filtered`, forwarded by pointer wrappers and `WithContext`, and unioned across inner appenders by `Async`). `Logger` exposes the precomputed pipeline mask (`Logger::level_mask()`, equal to `pipeline_filter_mask & union(append_masks)`) to prune disabled callsites in a single bitwise test before `Record` construction, and also skips per-appender delivery (including `Async` snapshotting and queueing) whenever an individual appender's mask excludes the record's level, while runtime-mutable narrowing filters return `MayDefer` so dynamic updates take effect immediately.

## Structured Key-Values, Contexts, and Macros

- Synchronous paths borrow records, keys, and values on the caller stack while preserving `'static` string provenance to avoid copies; across asynchronous boundaries, records promote into `'static + Send + Sync` owned snapshots that preserve field insertion order and last-entry-wins duplicate-key lookup semantics.
- `Record::message()` returns an optional `Message` with either text or deferred format arguments. `Record::to_owned()` captures the rendered text on the calling thread. `RecordOwned::as_record()` borrows that text directly, preserving static strings and the distinction between absent and empty messages.
- Logforth keeps structured data strictly in two namespaces alongside strongly-typed `Record` header fields (`time`, `level`, `module_path`, `file`, `line`, `column`): `Record::attributes()` returns the event's `kv::Fields` for layouts and structured appenders, and `Context` carries logger-bound and execution-scoped context fields (`Logger::with_fields`, thread-local, task-local, and trace spans).
- Native logging macros accept optional bracketed `"key" = value` key-values and/or a `format_args!` message. String literals in macro key-values preserve `'static` provenance automatically across owned snapshots (use `kv::Value::static_str` for named `&'static str` constants). Logger and level expressions evaluate once; key-values and format arguments evaluate at most once when the logger's level mask includes the level while borrowing non-`Copy` locals in place. Borrowed `kv::Value` instances remain synchronous stack values without `Send` or `Sync` bounds so `!Sync` and `!Send` inputs (such as `fmt::Arguments`, `Box<dyn Error>`, `Rc`, `RefCell`, and `LazyCell`) work directly with `kv::display`, `kv::debug`, `kv::lazy`, and `kv::serde`; inside `Send` futures, await expressions that follow a key-value field must be awaited before the macro call.
- Context traversal may run multiple times per record and must remain side-effect-free. Scoped thread-local and task-local contexts shadow outer entries for the same key and restore them automatically when exiting the scope.
- [`BaggageContext`](contexts/baggage/README.md) reads selected string fields from a shared request snapshot in both synchronous and asynchronous code. The application chooses which fields can enter logs. Typed local fields keep their native `Value` representation and scope rules.
- `Fatal` severities record event importance metadata only and neither flush buffers nor terminate the process.

## Error Handling and Operational Safety

- `Error` boxes its message and causal source chain so `Result<(), Error>` occupies a single pointer word on hot formatting, visiting, and appending paths.
- Format error and panic messages as a lowercase single clause with no trailing period, using `failed to <verb> <object>` for failed operations and direct state or precondition clauses otherwise; place `{:?}` directly after the noun without a colon (reserving `: ` for `{:#}` cause chains and backticked `display()` for paths), name the component with caller-domain nouns rather than internal mechanics, and attach causes via `Error::with_source` without repeating inner or outer wording.
- Logging pipelines must never panic on runtime operational failures such as out-of-range timestamps, broken pipes, closed descriptors, log rotation or retention errors, or fallible wire serialization. Leaf components return structured `Error`s (committing active record writes before surfacing post-write rollover or cleanup errors), synchronous execution roots route recoverable `Error`s to `ErrorSink` while asynchronous workers additionally isolate unwind panics via `ErrorSink`, and `ErrorSink` implementations silently absorb their own delivery failures without panicking or routing records back into their owning `Logger`.
- User `Display` and `Debug` formatting and value destruction execute outside appender I/O locks.
- Thread-local and task-local contexts access thread-local storage exclusively via fallible lookups (`LocalKey::try_with`) so logging during thread teardown degrades to an empty context instead of aborting.
- Because Rust does not run destructors on `static` items at process exit, asynchronous or batching appenders expose dedicated lifecycle handles (such as `AsyncGuard` or external SDK providers) bound in `main` so in-flight records drain deterministically on shutdown even when `Logger` handles live in statics.

## Caller and Environment Assumptions

Logforth handles runtime operational failures such as I/O, rotation, serialization errors, and thread teardown, but trusts callers and extensions to honor standard Rust and trait contracts rather than defending against adversarial or pathological inputs:

- Extension implementations uphold their documented contracts. Logforth does not add secondary recovery layers or tests for contract violations; the sole exception is asynchronous workers isolating unwind panics from inner appenders.
- User formatting implementations follow Rust's `core::fmt` contract and return errors only when the underlying writer fails, whereas `serde::Serialize` failures are treated as legitimate operational errors. Serializer length hints and nesting depth are trusted as given, and allocation failure follows standard library abort semantics.
- Extension implementations and user formatting callbacks do not re-enter their owning pipeline, mutate a context being visited, or access a `ValueLazy` from its own initializer. Such reentrancy remains memory-safe but may deadlock, panic, or drop records.
- Application control threads outside the pipeline own and drop lifecycle handles. Dropping a guard closes intake so every accepted record drains before shutdown completes, while applications needing concurrent producers to finish emitting still stop producers before dropping the handle, and downstream buffered appenders keep their own shutdown boundaries.
- Prefer documenting a boundary over adding runtime guards, extra state machines, or hot-path overhead for contract violations, reentrant executors, or contrived inputs.

## Ecosystem Interop

- Ecosystem bridges (such as `logforth-bridge-log` for the `log` facade) adapt external logging facades onto an explicit `Logger`, using `Logger::level_mask` as a conservative, false-negative-free pre-check and deferring prefix or context filtering to the pipeline and its `Filtered` appenders.
- Libraries seeking ambient global logging emit via ecosystem facades directly, whereas libraries adopting Logforth natively accept an injected `Logger` defaulting to `Logger::noop()`.

## Appendix: Key-Value Naming Conventions

### Well-Known Shared Keys

- Unprefixed well-known keys preserve standard field names in external log outputs while coordinating typed context between contexts, layouts, and appenders:

| Key             | Value Type     | Producers         | Consumers and Semantics                                                                                                           |
| :-------------- | :------------- | :---------------- | :-------------------------------------------------------------------------------------------------------------------------------- |
| `"trace_id"`    | `str` (32 hex) | `FastraceContext` | Extracted by `GoogleCloudLoggingLayout` (`logging.googleapis.com/trace`) and `OpenTelemetryLog` (`LogRecord::set_trace_context`)  |
| `"span_id"`     | `str` (16 hex) | `FastraceContext` | Extracted by `GoogleCloudLoggingLayout` (`logging.googleapis.com/spanId`) and `OpenTelemetryLog` (`LogRecord::set_trace_context`) |
| `"trace_flags"` | `str` (2 hex)  | `FastraceContext` | Extracted by `GoogleCloudLoggingLayout` (`logging.googleapis.com/trace_sampled`, bit 0) and `OpenTelemetryLog` (`TraceFlags`)     |

### Precedence and Reserved Top-Level Fields

- Explicit record attributes take precedence over ambient `Context` entries in flat or deduplicating targets: `GoogleCloudLoggingLayout` deduplicates into key-sorted maps with explicit key-values overriding `Context` entries, `OpenTelemetryLog` (by default) deduplicates in source order with last-entry-wins precedence, and machine-parsed flat streams (`LogfmtLayout` and `FastraceEvent`) emit active `Context` entries before `Record::attributes()` in source order so last-entry-wins consumers let explicit key-values override contexts.
- Human-readable layouts (`PlainTextLayout`, `TextLayout`), namespace-isolated nested layouts (`JsonLayout` with separate `attributes` and `context` objects), and multi-value appenders (`Journald`, followed by appender-wide extra fields) emit `Record::attributes()` before `Context` entries so event-specific key-values appear immediately after the message without cross-source deduplication.
- Flat layouts and protocol appenders emit record metadata and structured entries in a single flat namespace; avoid reusing reserved top-level field names such as `timestamp`, `level`, `severity`, `message`, `module`, `module_path`, `file`, `line`, `column`, `position`, or `code.*` when targeting flat outputs.
