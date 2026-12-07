---
name: release
description: Plan, prepare, publish, and tag a Logforth partial or workspace-wide multi-crate release on crates.io using `cargo x release`.
---

# Release

Use this skill when planning, preparing, or publishing a Logforth release.

## Core Invariants

- **Four-tier publishable DAG**: Logforth publishes 18 crates across four dependency tiers (`libs/*` -> `logforth-core` -> peripheral `0.x` crates -> `logforth` facade; workspace-only `examples`, `tests-integration`, and `xtask` are never published).
- **Partial releases by default**: Bump and publish only crates with user-observable changes or SemVer-propagated dependency updates rather than bumping the entire workspace in lockstep, unless `logforth-core` itself introduces a breaking change or a workspace-wide MSRV increase applies. Do not bump `logforth` solely to create a changelog anchor when releasing underlying or standalone crates compatibly.
- **Single frozen `RELEASE_COMMIT`**: Prepare all version bumps, documentation updates, `Cargo.lock` refreshes, and `changes/archive.toml` entries in one reviewed pull request merged to `main`, then publish and push signed Git tags directly from that merged commit. Do not edit `changes/archive.toml` by hand.
- **Three-component caret bounds without `=`**: Keep `version = "X.Y.Z"` caret requirements in `[workspace.dependencies]` (never exact `=X.Y.Z` pins on stable releases), and raise external library dependency floors in `[workspace.dependencies]` only when Logforth requires a newly added upstream API or bug fix.
- **Explicit authorization for irreversible steps**: Drafting a release plan, running `cargo x release prepare`, and opening pull requests are reversible, whereas running `cargo x release publish` (without `--dry-run`) uploads to crates.io and pushes Git tags and requires explicit maintainer authorization.

## 1. Draft the Release Plan

Sync `origin/main` and tags, then inspect current crate versions and pending unreleased fragments:

```shell
git fetch origin main --tags
git status --short --branch
cargo x release
cargo x changelog
```

Compare each publishable crate against its own latest `<crate>-v<version>` tag (`git log <crate>-v<prev>..origin/main -- <crate_dir>`) alongside `changes/unreleased/*.toml`, then propagate versions up the DAG using pre-`1.0` SemVer (`0.x` minor for breaking changes, patch for compatible features or fixes) and Rust [RFC 1105](https://rust-lang.github.io/rfcs/1105-api-evolution.html) public-dependency rules:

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

Ensure every crate with direct user-facing changes has a matching entry in `changes/unreleased/<YYYY-MM-DD>-<topic>.toml` (downstream crates bumped solely for SemVer dependency propagation do not need synthetic filler entries, because `cargo x release prepare` records their updated `deps` snapshot and `cargo x changelog crate` composes upstream component changes automatically), then write a release plan file in `/tmp/release-plan.toml` (omit `date` during release preparation so `changes/archive.toml` stages entries without guessing the final publication date):

```toml
[crates]
logforth = "0.31.1"
logforth-append-file = "0.5.1"
logforth-layout-json = "0.5.1"
```

## 2. Prepare the Release Pull Request

Create a release-preparation branch (`chore: prepare for releasing <target>`) and apply the plan:

```shell
cargo x release prepare /tmp/release-plan.toml
rm -f /tmp/release-plan.toml
cargo x changelog crate <crate>
```

`cargo x release prepare` validates `changes/unreleased/*.toml` and `changes/archive.toml`, settles matching unreleased fragments and transitive normal workspace `deps` into staged `[<crate>."<version>"]` blocks in `changes/archive.toml` without `date` (rendered as `(staged)` by `cargo x changelog crate <crate>` and preserving unshipped crates on cross-crate fragments), updates `[package]` versions in each `<crate>/Cargo.toml` and `[workspace.dependencies]` in root `Cargo.toml`, rewrites hardcoded `https://docs.rs/<crate>/<version>/...` URLs across `README.md`, `<crate>/README.md`, and crate `src/**/*.rs` files, and refreshes `Cargo.lock` via `cargo update --workspace`. If the workspace MSRV (`rust-version`) changed, also update the MSRV badge in root `README.md`.

Run the validation suite locally before opening or updating the pull request:

```shell
cargo x lint
cargo x release publish --dry-run
cargo x check
cargo x test
```

Wait for required CI checks (`stable`, `nightly`, and MSRV across Linux, macOS, and Windows) to pass and merge the pull request into `main` once authorized.

## 3. Publish and Tag `RELEASE_COMMIT`

Once authorized to publish, check out the merged `RELEASE_COMMIT` on a clean working tree (or detached worktree) and run `cargo x release publish`:

```shell
git fetch origin main --tags
git checkout "${RELEASE_COMMIT}"
cargo x release
cargo x release publish --dry-run
cargo x release publish
```

`cargo x release publish` compares each publishable crate's `Cargo.toml` version against existing `<crate>-v<version>` Git tags as its single source of truth, orders untagged crates wave-by-wave across all versioned workspace dependencies (`logforth-core`, `logforth-logfmt`, and `logforth-syslog` -> peripheral extensions including `logforth-layout-json` -> `logforth-append-file` and `logforth-append-opentelemetry` -> `logforth`), uploads each crate to crates.io (`cargo publish --registry crates-io --locked --package <crate>`, skipping versions already live on crates.io so interrupted runs can be safely retried), creates and verifies GPG-signed annotated Git tags (`git tag --sign "<crate>-v<version>" --message "chore: Release <crate> version <version>" HEAD` and `git verify-tag`), and pushes the new tags to `origin`.

After publication and tag push complete, open a follow-up pull request stamping the actual UTC release date onto the staged entries in `changes/archive.toml`:

```shell
cargo x release date [<YYYY-MM-DD>]
cargo x lint
```
