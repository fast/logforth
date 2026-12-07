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

Sync `origin/main` and tags, inspect current release state and pending fragments, and generate a heuristic draft plan:

```shell
git fetch origin main --tags
git status --short --branch
cargo x release
cargo x changelog
cargo x release plan -o /tmp/release-plan.toml
```

`cargo x release plan` combines `changes/unreleased/*.toml`, per-crate `git diff <crate>-v<prev>..HEAD` checks (separating `README.md`-only and `docs.rs`-link-only edits from un-fragmented source changes in inline comments), and four-tier DAG propagation using pre-`1.0` SemVer (`0.x` minor for breaking changes, patch for compatible features or fixes) and Rust [RFC 1105](https://rust-lang.github.io/rfcs/1105-api-evolution.html) public-dependency rules:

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

Ensure every crate with direct user-facing changes has a matching entry in `changes/unreleased/<YYYY-MM-DD>-<topic>.toml` (downstream crates bumped solely for SemVer dependency propagation do not need synthetic filler entries, because `cargo x release prepare` records their updated `deps` snapshot and `cargo x changelog crate` composes upstream component changes automatically), then review and edit `/tmp/release-plan.toml` directly as needed (add or remove crates, adjust version bumps, and omit `date` during release preparation so `changes/archive.toml` stages entries without guessing the final publication date):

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

Once authorized to publish, check out the merged `RELEASE_COMMIT` on a clean working tree (or detached worktree) and run `cargo x release publish` (pass `--plan <plan.toml>` to constrain reconciliation to an explicit plan):

```shell
git fetch origin main --tags
git checkout "${RELEASE_COMMIT}"
cargo x release
cargo x release publish --dry-run
cargo x release publish
```

`cargo x release publish` reconciles three states across all target crates in wave-by-wave dependency order (`logforth-core`, `logforth-logfmt`, and `logforth-syslog` -> peripheral extensions including `logforth-layout-json` -> `logforth-append-file` and `logforth-append-opentelemetry` -> `logforth`), so interrupted runs can be safely repeated until converged:

- **crates.io**: uploads crates not yet live on crates.io (`cargo publish --registry crates-io --locked --package <crate>`) and skips already-published versions.
- **Local signed tags**: creates and verifies GPG-signed annotated `<crate>-v<version>` tags on `HEAD` (`git tag --sign` + `git verify-tag`); if a local tag already exists, verifies its signature and that it points to `HEAD` (or fetches and verifies the exact remote annotated tag object when present on `origin` and missing locally), failing fast on commit, signature, or tag-object mismatches.
- **Remote `origin` tags**: pushes every unpushed `<crate>-v<version>` tag via explicit refspecs (`git push --no-follow-tags origin refs/tags/<tag>:refs/tags/<tag>`), including verified local tags left unpushed by an earlier interrupted run, and verifies already-pushed tags point to the exact same annotated tag object and commit.

After publication and tag push complete, open a follow-up pull request stamping the actual UTC release date onto the staged entries in `changes/archive.toml`:

```shell
cargo x release date [<YYYY-MM-DD>]
cargo x lint
```
