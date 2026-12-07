# Repository Guidelines

This document is the single source of truth for workspace structure, development commands, Rust style, documentation contracts, testing, changelog rules, and pull request conventions for both human contributors and coding agents. Keep documented workflows synchronized with structural changes, and run `cargo x check`, `cargo x test`, and `cargo x lint` before submitting or handing work back.

For workspace architectural direction and cross-crate conventions, see [DESIGN.md](DESIGN.md).

## Workspace Layout

| Crate               | Purpose                                                                                                                           |
| ------------------- | --------------------------------------------------------------------------------------------------------------------------------- |
| `core`              | Zero-mandatory-dependency core library (`logforth-core`): `Logger`, `Record`, `kv`, native macros, and the five extension traits. |
| `logforth`          | Umbrella facade crate re-exporting `logforth-core`, optional peripheral crates behind feature flags, and `starter_log`.           |
| `appenders/*`       | Built-in appender crates (`async`, `fastrace`, `file`, `journald`, `opentelemetry`, `syslog`).                                    |
| `layouts/*`         | Built-in layout crates (`google-cloud-logging`, `json`, `logfmt`, `text`).                                                        |
| `filters/*`         | Built-in filter crates (`rustlog`).                                                                                               |
| `diagnostics/*`     | Built-in diagnostic context crates (`fastrace`, `task-local`).                                                                    |
| `bridges/*`         | Ecosystem bridge crates (`log`).                                                                                                  |
| `libs/*`            | Standalone utility crates that do not depend on `logforth-core`.                                                                  |
| `examples`          | Runnable end-to-end usage scenarios built over the `logforth` facade.                                                             |
| `tests-integration` | End-to-end and cross-crate integration tests (`logforth` and `logforth-core` across feature flags).                               |
| `xtask` (`x`)       | Workspace automation entrypoint exposed via the `cargo x` alias defined in `.cargo/config.toml`.                                  |

## Workflows

Use `cargo x` as the single entrypoint for repository checks and automation (read `cargo x --help` and `<subcommand> --help` for options):

```shell
cargo x build              # Compile all workspace packages and targets with all features
cargo x check              # Check workspace packages across feature configurations
cargo x test               # Run workspace tests with all features enabled (--no-capture supported)
cargo x lint               # Run nightly clippy, rustfmt, taplo, typos, hawkeye, and docsrs rustdoc checks
cargo x lint --fix         # Automatically apply clippy, rustfmt, taplo, and hawkeye fixes
cargo x changelog          # Browse and validate structured changelogs (see --help)
cargo x release            # Inspect, prepare, or publish workspace releases (see --help)
```

`cargo x lint` requires a `nightly` toolchain with `rustfmt` and `clippy`. CI also verifies both `stable` and the workspace MSRV (`rust-version` in `Cargo.toml`) across Linux, macOS, and Windows.

Declare workspace and external crate dependencies in root `Cargo.toml` with three-component caret requirements (`"X.Y.Z"`, never exact `=` pins). Raise external library dependency floors in `[workspace.dependencies]` only when Logforth requires a new upstream API, bug fix, or intentional baseline alignment; routine dependency updates should refresh `Cargo.lock` only (`.github/dependabot.yml` enforces `versioning-strategy: increase-if-necessary`).

Use the shared [deslopify skill](.agents/skills/deslopify/SKILL.md) to survey Logforth for simplifications or implement findings a maintainer has selected. During ordinary feature, refactor, and test work, apply a single self-cleanup pass before committing so defensive glue, premature helpers, restating comments, and literal-mirroring tests never enter commit history.

Use the shared [release skill](.agents/skills/release/SKILL.md) to prepare, verify, publish, and tag partial or workspace-wide crate releases.

## Rust Style

- **Modules and imports**: Order module headers as `//!` docs, `use` imports (`group_imports = "StdExternalCrate"`, `imports_granularity = "Item"`), out-of-line `mod` declarations, and items. Use `<module>/mod.rs` for multi-file modules, and do not split cohesive files prematurely. Group `mod` declarations with blank lines between `pub mod`, private `mod` with immediate `pub use self::...;` re-exports, and implementation-only private `mod` (`#[cfg(test)]` last), sorted alphabetically within each group; re-export subsystem interfaces from `mod.rs` and attach `#[cfg]` gates at module boundaries when possible. Place shared `use` imports at the top of the enclosing module, while keeping a `use` local to a function, block, or `match` arm when scoping avoids trait method ambiguity, isolates heavy helper-only namespaces, or keeps imports inside a `#[cfg(...)]` or `#[test]` item without `#[cfg]`-gating header imports or adding artificial test modules. Never spell `crate::...`, `super::...`, or `self::...` inline in expressions or type signatures: import intra-crate items via `use crate::...`, avoid `use super::...` and private `use self::...`, and reserve `use super::*;` for `#[cfg(test)]` and colocated benchmark modules. Inline `std::...`, `core::...`, or `<external_crate>::...` paths are welcome whenever simpler (one-off calls, avoiding `#[cfg]`-gated imports, or disambiguating collisions such as `core::error::Error` or `jiff::Timestamp` vs. `proto::Timestamp`). Preserve original names with meaningful module or crate qualification (`io::Error`, `fs::read`, `process::Command`, `atomic::Ordering`), and avoid `use ... as ...` aliases except `use ...::Trait as _;`.
- **Visibility**: Use three visibility tiers: private by default, plain `pub` inside private ancestor module trees, and `pub(crate)` for internal fields, constructors, or helpers reachable through `pub mod` or `pub use` re-exported types. Avoid `pub(super)` and `pub(in ...)`, and never widen visibility solely for cross-module tests.
- **Types, traits, and lints**: Name items by concrete role, keep a type and its primary `impl` together (public API before private helpers), and reserve `len` and `is_empty` for collection or slice-like views. Use `new` (with `Default` when parameterless and `const fn` when trivial), `with_*` for alternative required inputs, and `*Builder` for multi-option construction. Do not prefix struct, union, or enum-variant fields with `_` to silence warnings (which obscures construction sites and bypasses stale-lint checks); keep descriptive names and add `#[expect(dead_code, reason = "...")]` on unread ownership or guard fields, while keeping `_param` for unused parameters and `let _guard = ...;` for local RAII guards. Omit `PartialEq` and `Eq` when field equality would expose internal layout or history, avoid unnecessary generic bounds on custom `Debug` impls, reserve `#[must_use = "..."]` for lazy iterators or futures, guards, non-`Result` outcome or report types whose dismissal silently loses failures or resources, and `&self` methods easily mistaken for mutators (omitting routine `#[must_use]` on getters and consuming builders), and use `#[expect(..., reason = "...")]` instead of `#[allow(...)]` except when reachability genuinely varies across feature or toolchain matrices (with an explanatory comment).
- **Control flow and errors**: Keep abstractions at signatures, cohesive types, and module boundaries; inside functions, prefer linear control flow with guard returns, explicit `match` or `if let`, and explicit `for` loops for multi-step or fallible logic over premature helpers or uncontracted defensive glue. Return `Result<_, Error>` (keeping failing mutations atomic when practical) for recoverable runtime failures without panicking on operational I/O or formatting inputs (see [DESIGN.md](DESIGN.md#error-handling-and-operational-safety)), use empty values or `Option` for absent queries, reserve fail-fast panics for broken internal invariants, and preserve structured error context rather than parsing formatted strings. Treat `static` and `thread_local!` caches with strong skepticism: outside explicit context carriers, require a clear justification (such as a substantial measured win over a plain stack value) that outweighs teardown and retained-memory costs, or omit them.

## Documentation

- Keep each Markdown prose paragraph and list item on one source line, and format Markdown tables so their columns and delimiters align in the source.
- Keep workspace-wide architectural direction and cross-crate conventions in [DESIGN.md](DESIGN.md), and document crate-specific contracts, usage, and module invariants in each crate's rustdoc (`//!` and `///`), module comments, and self-contained `<crate>/README.md` without `../` parent-directory links.
- Document caller-observable contracts in `///` comments without leaking implementation details. Use noun phrases for types, third-person present-tense verbs for operations, and public API labels on intra-doc links (such as `` [`Layout`][logforth_core::layout::Layout] ``).
- Include `# Errors`, `# Panics`, `# Safety`, and trailing `# Examples` (with visible imports) only when applicable, explaining simple return values in the summary or body.
- Reserve `//` comments for non-obvious invariants, `// SAFETY:` preconditions, or external quirks rather than restating code, and preserve existing provenance and license notices.

## Testing

- Exercise observable contracts through public APIs in `tests-integration`, and keep `#[cfg(test)]` unit tests next to the implementation strictly for private invariants that black-box tests cannot reach cleanly.
- Every test must guard a realistic regression without mirroring literals, trivial control flow, static type guarantees, or non-contract `Debug` wording.
- Avoid test-only production hooks, and coordinate concurrent tests deterministically instead of sleeping.

## Changelog

- Record significant user-visible changes in the same pull request as one or more topic fragments under `changes/unreleased/<YYYY-MM-DD>-<topic>.toml` (using the creation date and a short kebab-case topic, such as `2026-12-06-async-guard.toml`; split into separate topic files when a pull request makes distinct changes to different crates), comparing the final behavior with each affected crate's latest `<crate>-v<version>` release tag rather than recording the sequence of commits that produced it. Root `CHANGELOG.md` is a static pointer page; browse locally with `cargo x changelog` (`unreleased` or `crate <name>`). Do not edit `changes/archive.toml` by hand.
- Before adding a breaking-change or bug-fix entry, verify from the latest release tag that the previous or faulty behavior was shipped. Check existing files in `changes/unreleased/` before creating a new fragment: if a follow-up pull request refines or reverts an unreleased change, update or remove the existing fragment file in place so only the final shipped contract is described.
- Include public API migrations, new capabilities, correctness or compatibility changes, and meaningful performance improvements. Exclude tests, internal refactors, documentation, CI, tooling, and dependency maintenance unless they change user-observable behavior relative to the latest release or resolve security advisories.
- Each fragment file defines `changes = [{ category = "...", text = "..." }, ...]` (`category` is `"breaking"`, `"notable"`, `"feature"`, `"improvement"`, `"performance"`, or `"fix"`) together with `crates = [...]` (complete publishable package names whose own public contract changed, such as `["logforth-core"]`; list `"logforth"` only for `starter_log`, facade re-export, or feature-flag changes, since `cargo x changelog crate <name>` automatically composes changes from normal workspace dependencies, or use `workspace = true` instead of `crates` for workspace-wide changes such as MSRV updates).
- Keep one coherent user-observable outcome per entry instead of chaining unrelated APIs together. Write concise, single-line `text` values without a leading bullet or repeated crate names, using consistent phrasing (`Remove ...`, `Replace ...`, `Rename ...`, `Upgrade ...`, or `<API> now ...` for breaking changes, `Add ...` for new features, imperative verbs for improvements, `Speed up ...`, `Reduce ...`, or `Avoid ...` for performance improvements, and `<API> now ...` or `<API> no longer ...` for bug fixes), giving required migration steps for breaking changes, and omitting pull request numbers, issue numbers, repository file links, discarded intermediate designs, and internal implementation mechanics.
- During release preparation, run `cargo x release plan` to generate an editable release plan TOML (`[crates]` mapping crate names to target versions, omitting `date` so staged entries render as `(staged)` prior to publication), review or adjust the plan as needed, and pass it to `cargo x release prepare <plan.toml>` to validate and settle matching unreleased fragments and transitive normal dependency snapshots (`deps`) into `[<crate>."<version>"]` blocks in `changes/archive.toml` while retaining unshipped crates on cross-crate fragments for future releases (releases up to `v0.31.0` remain archived in `CHANGELOG-OLD.md`). After publishing and pushing release tags, run `cargo x release date [<YYYY-MM-DD>]` to stamp the actual UTC release date onto staged blocks in `changes/archive.toml`.

## Pull Requests and Releases

- Sign off and GPG-sign every Git commit (`git commit -s -S`). Format pull request titles according to `.github/semantic.yml` and keep descriptions concise, using `Summary` for routine changes and adding `Design Notes` only when the design needs explanation.
- Do not use `cargo-release`. Draft and edit a release plan with `cargo x release plan`, prepare crate releases with `cargo x release prepare <plan.toml>` in a single reviewed pull request merged as a frozen `RELEASE_COMMIT` on `main`, then run `cargo x release publish` (pure crates.io topological upload via `cargo publish --registry crates-io --locked --package <crate>`) and `cargo x release tag` (GPG-signed annotated `<crate>-v<version>` tags verified against `HEAD` and pushed to `origin`) on `RELEASE_COMMIT`, using staged undated entries in `changes/archive.toml` as the single source of truth; see the [release skill](.agents/skills/release/SKILL.md) for the full checklist.
