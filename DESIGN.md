# Architectural Design Guidelines

Logforth treats each log record as a structured event. An application chooses where to send it. Each destination decides how to represent it. Keep the event useful to filters, formatters, and exporters without requiring any of them to parse another component's output.

These guidelines describe the behavior that components can rely on across crate boundaries. Crate documentation covers individual APIs, formats, and examples. [AGENTS.md](AGENTS.md) covers repository conventions.

## Scope and Crate Versioning

- Keep `logforth-core` small enough to stabilize independently. Its event model, pipeline, native macros, and extension traits have no mandatory third-party dependencies.
- Let the `logforth` facade, bridges, and integrations evolve independently of the core so changes to external SDKs and protocols stay local.
- Keep standalone libraries usable without Logforth.

## Pipeline Topology and Composition

An optional event name identifies what happened. Source location identifies where the event originated. An explicit `Logger` selects the channel and its policies. Each appender selects a destination. Applications can route events from one source to different channels and share a destination across channels.

- Keep logger handles cheap to clone. Derived handles inherit the parent's pipeline and add context without changing the parent or its other children. Deriving from a no-op logger skips allocation and field evaluation.
- Keep the five extension points open to third parties. Filters decide admission, contexts provide additional fields, layouts format bytes, appenders deliver records, and error sinks handle failures.
- Apply pipeline policies to every output. An output can add its own filters and context without affecting siblings. Deliver to eligible appenders in registration order.
- Give protocol appenders direct access to typed data. For byte streams, layouts append to the caller's buffer and preserve its existing contents. The appender owns record framing.

## Filtering and Fast-Path Pruning

Reject work early when it is safe to do so. A level hint must never exclude an event that a runtime filter or destination could accept. This includes filters that can change at runtime.

- Use the 24 OpenTelemetry severity levels consistently across the pipeline. Fatal severity alone neither terminates the process nor flushes outputs.
- Evaluate filters in registration order. The first acceptance or rejection decides the current chain. A chain of neutral decisions accepts the event. Acceptance in one chain leaves other chains free to decide.
- Native macros evaluate the logger and level once. Disabled levels skip name, field, and message arguments. For enabled levels, evaluate each argument expression at most once, regardless of the number of outputs.
- Skip work for excluded destinations, including asynchronous capture and queueing.

## Structured Key-Values, Contexts, and Macros

An event has a timestamp, a severity, and optional source information. Give related occurrences a stable, low-cardinality name such as `cache.opened`. Put per-occurrence values in attributes, request data in context, and human-readable text in the message. An empty name means unnamed. An absent message and an explicitly empty message have different meanings.

- Borrow data for synchronous delivery. Callers can log local values without giving up ownership or making those values safe to share across threads.
- Defer formatting and expensive field computation until needed. Checking for available message text must never force formatting. Traversing or looking up fields must leave lazy values unevaluated until a consumer reads them.
- Capture the name, message, attributes, and active context on the emitting thread before handing an event to another thread. Consumers can borrow the captured text directly. Keep structured values typed and preserve static borrows and message presence across snapshots.
- Keep event attributes separate from logger and execution context. Attribute traversal preserves insertion order and repeated keys. Lookup returns the last matching entry. These rules also apply to nested fields.
- Contexts may be visited more than once per event. Keep traversal free of side effects. Inner thread and task scopes shadow matching outer keys and restore them when the scope ends.

## Error Handling and Operational Safety

A logging failure should leave the application and other outputs able to continue.

- Return operational failures to the caller so the pipeline or worker can report them through its error sink. Describe the failed operation in a short lowercase clause and retain the underlying error as a source. Preserve records already written if later maintenance fails.
- Continue serving other destinations after an append failure. Asynchronous workers also isolate panics from their appenders. Error sinks absorb their own delivery failures and avoid recursive logging.
- Run user formatting and destructors outside appender I/O locks. Logging during thread teardown must tolerate unavailable context.
- Give applications explicit control over shutdown. Closing asynchronous intake drains accepted records even when logger handles remain alive. Buffered destinations define their own flush boundaries.

## Caller and Environment Assumptions

- Callers and extensions follow Rust's formatting and ownership contracts. Serialization may fail even when the writer is healthy.
- Extensions must avoid re-entering their own pipeline, mutating a context during traversal, or reading a lazy value from its own initializer.
- Applications own lifecycle handles outside the pipeline and stop producers before shutdown when all pending emissions must be accepted.
- Document these boundaries and keep the common path free of checks for caller contract violations.

## Ecosystem Interop

Libraries can accept an injected logger and default to a no-op handle. Applications that use a global logging facade can connect it to an explicit channel through a bridge. Preserve the source's routing identity and structured values, and leave admission decisions to the pipeline.

Keep ordinary logs unnamed. A bridge can use a distinct routing target as the event name while preserving the source module. Such a target can group several kinds of events. Filters and exporters read the name directly from `Record`. Never infer it from a message, attribute, or context key. In particular, `event_name` remains available to applications.

## Appendix: Key-Value Naming Conventions

### Well-Known Shared Keys

Trace context producers and consumers share these field names and encodings so destinations can populate their native trace metadata.

| Key           | Encoding                  | Meaning                             |
| :------------ | :------------------------ | :---------------------------------- |
| `trace_id`    | 32 hexadecimal characters | Trace identifier                    |
| `span_id`     | 16 hexadecimal characters | Span identifier                     |
| `trace_flags` | 2 hexadecimal characters  | Trace flags with bit 0 for sampling |

### Precedence and Reserved Top-Level Fields

Preserve separate attribute and context namespaces where the destination supports them. When a flat destination must choose between conflicting values, prefer explicit event attributes over context. Each layout or appender documents how its destination handles ordering, repeated keys, and reserved fields.

Avoid using metadata names such as `timestamp`, `level`, `severity`, `logforth.event.name`, `message`, `module`, `module_path`, `file`, `line`, `column`, `position`, and `code.*` for application fields in flat outputs.
