# Architectural Design Guidelines

This document states the workspace-wide architectural direction, pipeline invariants, and cross-crate conventions for Logforth. Concrete type signatures, crate-specific behavior, and runnable examples live in each crate's API documentation (`//!` and `///`) and self-contained `<crate>/README.md` files; repository workflows and style conventions live in [AGENTS.md](AGENTS.md).

## Scope and Crate Versioning

- `logforth-core` carries zero mandatory third-party dependencies so stabilizing `logforth-core 1.0` freezes the core pipeline, structured event model, and extension traits without coupling SemVer stability to external SDKs.
- The `logforth` umbrella facade and peripheral appenders, layouts, filters, diagnostics, and ecosystem bridges evolve on independent `0.x` tracks so external integrations (`opentelemetry`, `jiff`, `fastrace`, `log`, and system daemons) can upgrade at their own pace.
- Standalone crates under `libs/*` do not depend on `logforth-core` so external Rust projects can adopt them independently while peripheral `logforth-*` crates reuse the same implementations.

## Pipeline Topology and Composition

Logforth separates three concerns into distinct primitives:

| Dimension            | Question Answered                                         | Representation in Logforth                                                               |
| :------------------- | :-------------------------------------------------------- | :--------------------------------------------------------------------------------------- |
| Source location      | Where in the source tree was the event emitted?           | Compile-time `module_path`, `file`, `line`, and `column`                                 |
| Channel (`Logger`)   | Which reliability, schema, and lifecycle stream owns it?  | Explicit `Logger` handles and derived context handles sharing an immutable pipeline      |
| Fan-out (`Append`)   | Which output slices and destinations receive this stream? | Ordered `Append` sinks and combinators (`Filtered`, `WithDiagnostic`, `Async`) in a DAG |

- `Logger` is a single-word `Clone` handle over a shared immutable pipeline, with no ambient global singleton in `logforth-core`. Applications expose process-wide channels through explicit statics or dependency injection, derive lightweight context-bound handles via `Logger::with_fields` and `Logger::with_diagnostic` (sharing the underlying pipeline without duplicating sinks), and libraries accepting an optional logger default to a zero-allocation `Logger::noop()`.
- All five extension points (`Filter`, `Diagnostic`, `Layout`, `Append`, and `ErrorSink`) are open object-safe traits paired with concrete types rather than closed enums or ad-hoc callbacks, forwarding owned and shared pointers (`Box<T>`, `Arc<T>`, and `&'static T`) so loggers and appender combinators compose as a directed acyclic graph. `Diagnostic` omits a `'static` supertrait bound so decorators (`WithDiagnostic`, derived handles) can chain stack-borrowed per-call context without allocation, enforcing `'static` only when registering long-lived diagnostics on `LoggerBuilder`, `Logger::with_diagnostic`, or `WithDiagnostic`.
- `Append` consumes structured records and diagnostics directly so protocol-native sinks encode typed fields without intermediate text serialization, whereas byte-stream sinks compose a `Layout` internally. `Layout` appends formatted bytes into reusable caller-supplied buffers without modifying prior contents or adding record framing (such as trailing newlines, which belong to the owning `Append`).
- Configuration placement follows pipeline role: `LoggerBuilder` configures pipeline-wide admission filters, diagnostics, ordered appenders, and the pipeline `ErrorSink` (returning `Logger::noop()` when no appenders are registered); per-output filtering and diagnostics compose directly on the consumer DAG via `append::Filtered` and `append::WithDiagnostic`; and out-of-band executors such as `Async` manage their own worker `ErrorSink`.

## Filtering and Fast-Path Pruning

- Severity levels align 1-to-1 with the 24 OpenTelemetry severity numbers (`1..=24`), fitting in a compact `u8` with niche space and enabling single-register 24-bit `LevelMask` bitsets.
- Filter chains evaluate a tri-state outcome in registration order at both the pipeline boundary and inside `append::Filtered`: `Reject` drops the record from the current chain, `Accept` short-circuits remaining filters in the current chain to support context-driven dynamic promotion ahead of downstream thresholds, and `Neutral` passes control onward (accepting the record if all filters finish `Neutral`).
- Each `Filter` reports its most permissive outcome per level (`Accept > Neutral > Reject`) at build time and each `Append` reports its accepted `LevelMask` (`LevelMask::ALL` by default, narrowed by `Filtered`, forwarded by pointer wrappers and `WithDiagnostic`, and unioned across inner sinks by `Async`). `Logger` precomputes the pipeline mask (`pipeline_filter_mask & union(append_masks)`) to prune disabled callsites in a single bitwise test before `Record` construction, and also skips per-appender delivery (including `Async` snapshotting and queueing) whenever an individual appender's mask excludes the record's level, while runtime-mutable narrowing filters return `Neutral` so dynamic updates take effect immediately.

## Structured Key-Values, Diagnostics, and Macros

- Synchronous paths borrow records, keys, values, and metadata on the caller stack while preserving `'static` string provenance to avoid copies; across asynchronous boundaries, records promote into `'static + Send + Sync` owned snapshots that preserve field insertion order and last-entry-wins duplicate-key lookup semantics.
- Logforth separates structured key-values into three distinct namespaces rather than adding ad-hoc optional fields to `Record`: `Record::key_values()` carries application-domain event fields rendered by all layouts and structured sinks, `Diagnostic` carries logger-bound and execution-scoped context (such as `Logger::with_fields`, thread-local, task-local, and trace spans), and `Record::metadata()` carries extensible out-of-band record metadata (such as `"event.name"` or bridge routing keys) consumed opt-in by filters and protocol sinks without polluting domain attributes.
- Native logging macros accept an optional `metadata: ["key" = value, ...]` clause ahead of bracketed `"key" = value` domain fields and `format_args!`. String literals in macro fields preserve `'static` provenance automatically across owned snapshots (use `kv::static_str` for named `&'static str` constants). Logger and level expressions evaluate once; enabled metadata, structured fields, and format arguments evaluate at most once while borrowing non-`Copy` locals in place. Eager projection into `Send + Sync` borrowed values avoids holding `&T` across `.await` for `!Sync` locals (such as `Cell`), whereas `!Send` temporaries created inline in a field expression (such as `Rc::new(...)`) still live until the end of the macro statement and must be extracted or awaited separately inside `Send` futures.
- Diagnostic traversal may run multiple times per record and must remain side-effect-free. Scoped thread-local and task-local diagnostics shadow outer entries for the same key and restore them automatically when exiting the scope.
- `Fatal` severities record event importance metadata only and neither flush buffers nor terminate the process.

## Error Handling and Operational Safety

- `Error` boxes its message and causal source chain so `Result<(), Error>` occupies a single pointer word on hot formatting, visiting, and appending paths.
- Format error and panic messages as a lowercase single clause with no trailing period, using `failed to <verb> <object>` for failed operations and direct state or precondition clauses otherwise; place `{:?}` directly after the noun without a colon (reserving `: ` for `{:#}` cause chains and backticked `display()` for paths), name the component with caller-domain nouns rather than internal mechanics, and attach causes via `Error::with_source` without repeating inner or outer wording.
- Logging pipelines must never panic on runtime operational failures such as out-of-range timestamps, broken pipes, closed descriptors, log rotation or retention errors, or fallible wire serialization. Leaf components return structured `Error`s (committing active record writes before surfacing post-write rollover or cleanup errors), synchronous execution roots route recoverable `Error`s to `ErrorSink` while asynchronous workers additionally isolate unwind panics via `ErrorSink`, and `ErrorSink` implementations silently absorb their own delivery failures without panicking or routing records back into their owning `Logger`.
- User `Display` and `Debug` formatting and value destruction execute outside appender I/O locks.
- Thread-local and task-local diagnostics access thread-local storage exclusively via fallible lookups (`LocalKey::try_with`) so logging during thread teardown degrades to an empty context instead of aborting.
- Because Rust does not run destructors on `static` items at process exit, asynchronous or batching sinks expose dedicated lifecycle handles (such as `AsyncGuard` or external SDK providers) bound in `main` so in-flight records drain deterministically on shutdown even when `Logger` handles live in statics.

## Caller and Environment Assumptions

Logforth handles runtime operational failures such as I/O, rotation, serialization errors, and thread teardown, but trusts callers and extensions to honor standard Rust and trait contracts rather than defending against adversarial or pathological inputs:

- Extension implementations uphold their documented contracts. Logforth does not add secondary recovery layers or tests for contract violations; the sole exception is asynchronous workers isolating unwind panics from inner appenders.
- User formatting implementations follow Rust's `core::fmt` contract and return errors only when the underlying writer fails, whereas `serde::Serialize` failures are treated as legitimate operational errors. Serializer length hints and nesting depth are trusted as given, and allocation failure follows standard library abort semantics.
- Extension implementations and user formatting callbacks do not re-enter their owning pipeline, mutate a diagnostic being visited, or access a `ValueLazy` from its own initializer. Such reentrancy remains memory-safe but may deadlock, panic, or drop records.
- Application control threads outside the pipeline own and drop lifecycle handles. Dropping a guard closes intake so every accepted record drains before shutdown completes, while applications needing concurrent producers to finish emitting still stop producers before dropping the handle, and downstream buffered sinks keep their own shutdown boundaries.
- Prefer documenting a boundary over adding runtime guards, extra state machines, or hot-path overhead for contract violations, reentrant executors, or contrived inputs.

## Ecosystem Interop

- Ecosystem bridges (such as `logforth-bridge-log` for the `log` facade) adapt external logging facades onto an explicit `Logger`, using `Logger::enabled` as a conservative, false-negative-free pre-check and deferring prefix or context filtering to the pipeline and its `Filtered` appenders.
- Libraries seeking ambient global logging emit via ecosystem facades directly, whereas libraries adopting Logforth natively accept an injected `Logger` defaulting to `Logger::noop()`.

## Appendix: Key-Value Naming Conventions

### Well-Known Record Metadata (`Record::metadata()`)

- Extensible record-level metadata lives in `Record::metadata()` separately from application `Record::key_values()` so filters and protocol sinks can opt into structured hints without leaking internal keys into domain attributes:

| Key            | Value Type     | Producers                                                                   | Consumers and Semantics                                                                                |
| :------------- | :------------- | :-------------------------------------------------------------------------- | :----------------------------------------------------------------------------------------------------- |
| `"event.name"` | `&'static str` | Native macros (`metadata: ["event.name" = "..."]`) or `RecordBuilder`       | Mapped by `OpentelemetryLog` to `LogRecord::set_event_name` when static provenance is preserved        |
| `"log.target"` | `str`          | `LogBridge` (when `log::Record::target()` differs from `module_path`)       | Matched by `RustLogFilter` before falling back to `Record::module_path`; ignored by standard layouts   |

### Reserved Prefix (`logforth.*`)

- Keys prefixed with `logforth.` in `Record::key_values()` and `Record::metadata()` are reserved by Logforth. Adding new `logforth.*` keys in minor releases is SemVer-compatible; application code must not emit `logforth.*` keys for domain fields unless intentionally invoking a documented behavior.

### Well-Known Shared Keys

- Unprefixed well-known keys preserve standard field names in external log outputs while coordinating typed context between diagnostics, layouts, and appenders:

| Key          | Value Type  | Producers            | Consumers and Semantics                                                                                                           |
| :----------- | :---------- | :------------------- | :-------------------------------------------------------------------------------------------------------------------------------- |
| `"trace_id"` | `str` (hex) | `FastraceDiagnostic` | Extracted by `GoogleCloudLoggingLayout` (`logging.googleapis.com/trace`) and `OpentelemetryLog` (`LogRecord::set_trace_context`)  |
| `"span_id"`  | `str` (hex) | `FastraceDiagnostic` | Extracted by `GoogleCloudLoggingLayout` (`logging.googleapis.com/spanId`) and `OpentelemetryLog` (`LogRecord::set_trace_context`) |
| `"sampled"`  | `bool`      | `FastraceDiagnostic` | Extracted by `GoogleCloudLoggingLayout` (`logging.googleapis.com/trace_sampled`) and `OpentelemetryLog` (`TraceFlags`)            |

### Precedence and Reserved Top-Level Fields

- Structured key-values and diagnostic entries are visited in source order: targets that enforce unique keys in a shared namespace (such as `GoogleCloudLoggingLayout` and `OpentelemetryLog` by default) resolve collisions using last-entry-wins precedence with explicit `Record::key_values()` overriding `Diagnostic` entries, whereas stream layouts and multi-value sinks (such as `TextLayout`, `LogfmtLayout`, `JsonLayout`, and `Journald`) emit entries without cross-source deduplication.
- Nested layouts isolate structured entries under dedicated sub-objects (`attributes` and `context`), whereas flat layouts and protocol sinks emit record metadata and key-values in a single flat namespace; avoid reusing reserved top-level field names such as `timestamp`, `level`, `severity`, `message`, `module`, `module_path`, `file`, `line`, `column`, `position`, or `code.*` when targeting flat sinks.
