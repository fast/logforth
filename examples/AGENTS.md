# Example Style

- Start each example with concise `//!` module documentation describing the scenario and the behavior it demonstrates.
- Omit run commands, basic Cargo instructions, and comments that merely restate the code. Assume readers know how to run a Rust example.
- Keep each example self-contained and runnable offline without external daemons or leftover files in the repository working tree.
- Focus each example on one coherent user question, explaining non-obvious semantic differences beside the code rather than cataloging unrelated primitives.
- Keep example explanations in the example source. The repository README only needs a concise entry point.
- Register each example in `examples/Cargo.toml` with an explicit `[[example]]` section pointing to `src/<name>.rs`.
