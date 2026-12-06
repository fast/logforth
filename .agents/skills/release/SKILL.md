---
name: release
description: Prepare, verify, publish, and tag a Logforth partial or workspace-wide multi-crate release on crates.io, keeping manifests, documentation links, changelogs, and signed Git tags aligned on a single release commit.
---

# Release

Use this skill when planning, preparing, verifying, or publishing a Logforth release.

## Core Invariants

- **Four-tier publishable DAG**: Logforth publishes 18 crates across four dependency tiers (`libs/*` -> `logforth-core` -> peripheral `0.x` crates -> `logforth` facade; workspace-only `examples`, `tests-integration`, and `xtask` are never published).
- **Partial releases by default**: Bump and publish only crates with user-observable changes or SemVer-propagated dependency updates rather than bumping the entire workspace in lockstep, unless `logforth-core` itself introduces a breaking change or a workspace-wide MSRV increase applies. Do not bump `logforth` solely to create a changelog anchor when releasing underlying or standalone crates compatibly.
- **Single frozen `RELEASE_COMMIT`**: Prepare all version bumps, documentation updates, `Cargo.lock` refreshes, and undated structured changelog archive entries in one reviewed pull request merged to `main`; never generate per-crate version-bump commits directly on `main`.
- **Three-component caret bounds without `=`**: Keep `version = "X.Y.Z"` caret requirements in `[workspace.dependencies]` (never exact `=X.Y.Z` pins on stable releases), and raise external library dependency floors in `[workspace.dependencies]` only when Logforth requires a newly added upstream API or bug fix.
- **Explicit authorization for irreversible steps**: Preparing branches, running checks, and drafting pull requests are safe, whereas `cargo publish` and pushing Git tags are irreversible and require explicit maintainer authorization.

## 1. Scope the Release and Choose Target Versions

Sync `origin/main` and existing tags before inspecting diffs and pending fragments:

```shell
git fetch origin main --tags
git status --short --branch
cargo x release
cargo x changelog unreleased
```

Compare each publishable crate against its own latest `<crate>-v<version>` tag (`git log <crate>-v<prev>..origin/main -- <crate_dir>`) alongside `changes/unreleased/pr-*.toml`, then propagate versions up the DAG using pre-`1.0` SemVer (`0.x` minor for breaking changes, patch for compatible features or fixes) and Rust [RFC 1105](https://rust-lang.github.io/rfcs/1105-api-evolution.html) public-dependency rules:

| Tier                     | Crates                                                                | Versioning and Propagation Rule                                                                                                                                                                                                                                                                                                                                                                    |
| :----------------------- | :-------------------------------------------------------------------- | :------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| 1. Standalone libraries  | `logforth-logfmt`, `logforth-syslog`                                  | Independent `0.x` tracks with no `logforth-core` dependency. A breaking `0.x` bump in `logforth-logfmt` (private dependency of `logforth-layout-logfmt`) requires only a patch bump in `logforth-layout-logfmt`, whereas a breaking `0.x` bump in `logforth-syslog` (publicly re-exported by `logforth-append-syslog`) propagates breaking `0.x` bumps to `logforth-append-syslog` and `logforth`. |
| 2. Core                  | `logforth-core`                                                       | Compatible fixes or additions bump patch (`0.5.x`). A breaking `0.x` bump propagates breaking bumps across all 14 peripheral crates and `logforth`.                                                                                                                                                                                                                                                |
| 3. Peripheral extensions | `appenders/*`, `layouts/*`, `filters/*`, `diagnostics/*`, `bridges/*` | Independent `0.x` tracks. A breaking `0.x` bump in any peripheral crate requires a breaking `0.x` minor bump in `logforth` (which publicly re-exports it behind a feature flag) while leaving `logforth-core` and unaffected peripheral crates untouched.                                                                                                                                          |
| 4. Umbrella facade       | `logforth`                                                            | Bumps `0.x` minor on facade API breaks, MSRV increases, or breaking updates to any re-exported crate; bumps patch on compatible facade changes or when intentionally raising `[workspace.dependencies]` floors to guarantee underlying fixes or additions.                                                                                                                                         |

For every crate receiving a patch bump (or left unbumped despite source changes), verify SemVer compatibility against the published crates.io baseline:

```shell
cargo semver-checks check-release --package <crate>
```

## 2. Prepare the Release Pull Request

Ensure every crate scheduled for a bump has at least one user-facing or dependency-upgrade entry under `changes/unreleased/pr-<number>.toml`, then create a single release-preparation branch and pull request (`chore: prepare for releasing <target>`) using `cargo x release prepare`:

```shell
cargo x release prepare <crate>=<version> ...
cargo x changelog crate <crate>
```

`cargo x release prepare` validates SemVer normal-dependency propagation (requiring normal dependents to bump alongside breaking `0.x` bumps), updates `[package]` versions in each `<crate>/Cargo.toml` and `[workspace.dependencies]` in root `Cargo.toml`, rewrites hardcoded `https://docs.rs/<crate>/<version>/...` URLs across `README.md`, `<crate>/README.md`, and crate `src/**/*.rs` files, settles matching unreleased fragments into undated `[<crate>."<version>"]` blocks in `changes/archive.toml` (rolling back file edits if changelog validation fails), and refreshes `Cargo.lock` via `cargo update --workspace`. If the workspace MSRV (`rust-version`) changed, also update the MSRV badge in root `README.md`. If the release branch is later rebased onto new `main` commits before merging, re-check `cargo x changelog unreleased` and fold any newly landed fragments for bumped crates into their undated `[<crate>."<version>"]` blocks.

Run the full repository validation suite locally before opening or updating the pull request:

```shell
cargo x lint
cargo x changelog check
cargo x release publish --dry-run
cargo x check
cargo x test
```

Wait for required CI checks (`stable`, `nightly`, and MSRV across Linux, macOS, and Windows) to pass and merge the pull request into `main` once authorized.

## 3. Verify the Frozen `RELEASE_COMMIT`

Record the merged commit SHA on `origin/main` as `RELEASE_COMMIT` and inspect it from a clean detached worktree outside the repository:

```shell
RELEASE_DIR="$(mktemp -d "${TMPDIR:-/tmp}/logforth-release.XXXXXX")"
git fetch origin main --tags
git worktree add --detach "${RELEASE_DIR}/checkout" "${RELEASE_COMMIT}"
cd "${RELEASE_DIR}/checkout"
test -z "$(git status --porcelain)"
```

Verify the frozen snapshot end-to-end (substituting the workspace `rust-version` from root `Cargo.toml` for `<msrv>`):

```shell
cargo x lint
cargo x changelog check
cargo x check
cargo x test
RUSTUP_TOOLCHAIN=<msrv> cargo x check
RUSTUP_TOOLCHAIN=<msrv> cargo x test
```

Verify the active release batch, packaged manifests, and tag plan from the frozen snapshot:

```shell
cargo x release
cargo x release publish --dry-run
cargo x release tag --dry-run
```

`cargo x release publish --dry-run` checks `cargo package --list --locked` for every crate in the active release batch and runs `cargo publish --dry-run --locked` for every crate whose bumped workspace dependencies (including versioned `dev-dependencies`) are already published on crates.io, deferring live-registry `--dry-run` on downstream batch crates until their upstream dependencies are uploaded.

If any check fails, land the fix through a new reviewed pull request on `main` and advance `RELEASE_COMMIT` before publishing or tagging.

## 4. Publish Updated Crates in Topological Order

Once authorized to publish, upload the active release batch from the detached `RELEASE_COMMIT` checkout:

```shell
cargo x release publish
```

`cargo x release publish` verifies a clean working tree, resolves the active release batch by cross-checking undated `[<crate>."<version>"]` blocks in `changes/archive.toml` against `Cargo.toml` and local `<crate>-v<version>` Git tags, orders crates wave-by-wave across all versioned workspace dependencies (`logforth-core`, `logforth-logfmt`, and `logforth-syslog` -> peripheral extensions including `logforth-layout-json` -> `logforth-append-file` and `logforth-append-opentelemetry` -> `logforth`), skips crates already live on crates.io (`cargo info <crate>@<version> --registry crates-io`) so retries after rate limits or transient network failures remain idempotent, and runs `cargo publish --locked --package <crate>`.

## 5. Tag Published Crates and Record the Release Date

Create, verify, and push GPG-signed annotated Git tags on `RELEASE_COMMIT` **strictly for the crates in the active release batch**:

```shell
test "$(git rev-parse HEAD)" = "${RELEASE_COMMIT}"
cargo x release tag --push
```

`cargo x release tag` verifies a clean working tree and crates.io availability for each crate in the active batch, creates `<crate>-v<version>` with message `"chore: Release <crate> version <version>"` (`git tag --sign`), verifies every signature (`git verify-tag`), and leaves unchanged crates' tags untouched (omit `--push` to create and verify tags locally before pushing).

Confirm docs.rs builds for the published crates, remove the temporary detached worktree (`git worktree remove "${RELEASE_DIR}/checkout" && rm -rf "${RELEASE_DIR}"`), and open a follow-up pull request recording the actual UTC publication date on all undated blocks in `changes/archive.toml`:

```shell
cargo x release date <YYYY-MM-DD>
cargo x lint
cargo x changelog check
```
