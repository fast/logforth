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
- **Explicit authorization for irreversible steps**: Reviewing `cargo x release`, running `cargo x release prepare`, and opening pull requests are reversible, whereas dispatching `.github/workflows/release.yml` with `dry_run=false` (or running `cargo x release publish` without `--dry-run`) uploads to crates.io and `cargo x release tag` (without `--dry-run`) pushes signed Git tags; both require explicit maintainer authorization.

## 1. Review the Release Scope

Sync `origin/main` and tags, then inspect current release state, pending fragments, and the heuristic release suggestion:

```shell
git fetch origin main --tags
git status --short --branch
cargo x release
cargo x changelog unreleased
```

When nothing is staged yet, `cargo x release` prints a `Suggested release:` summary combining `changes/unreleased/*.toml`, per-crate commit counts since each crate's latest `<crate>-v<prev>` tag, and four-tier DAG propagation using pre-`1.0` SemVer (`0.x` minor for breaking changes, patch for compatible features or fixes) and Rust [RFC 1105](https://rust-lang.github.io/rfcs/1105-api-evolution.html) public-dependency rules, along with a ready-to-edit `cargo x release prepare ...` command:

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

Ensure every crate with direct user-facing changes has a matching entry in `changes/unreleased/<YYYY-MM-DD>-<topic>.toml` (downstream crates bumped solely for SemVer dependency propagation do not need synthetic filler entries, because `cargo x release prepare` records their updated `deps` snapshot and `cargo x changelog crate` composes upstream component changes automatically), then adjust the suggested `CRATE=VERSION` list as needed.

## 2. Prepare the Release Pull Request

Create a release-preparation branch (`chore: prepare for releasing <target>`) and run `cargo x release prepare` with the chosen `CRATE=VERSION` pairs:

```shell
cargo x release prepare logforth-append-file=0.5.1 logforth-layout-json=0.5.1 logforth=0.31.1
cargo x changelog crate <crate>
```

`cargo x release prepare` validates `changes/unreleased/*.toml`, `changes/archive.toml` (refusing to mix two staged releases before `cargo x release date` finishes the prior batch), and public-dependency breaking propagation, settles matching unreleased fragments and transitive normal workspace `deps` into staged `[<crate>."<version>"]` blocks in `changes/archive.toml` without `date` (rendered as `(staged)` by `cargo x changelog crate <crate>` and preserving unshipped crates on cross-crate fragments), updates `[package]` versions in each `<crate>/Cargo.toml` and `[workspace.dependencies]` in root `Cargo.toml`, rewrites hardcoded `https://docs.rs/<crate>/<version>/...` URLs across `README.md`, `<crate>/README.md`, and crate `src/**/*.rs` files, and refreshes `Cargo.lock` via `cargo update --workspace`. If the workspace MSRV (`rust-version`) changed, also update the MSRV badge in root `README.md`.

Run the validation suite locally before opening or updating the pull request:

```shell
cargo x lint
cargo x changelog check
cargo x release publish --dry-run
cargo x release tag --dry-run
cargo x check
cargo x test
```

Wait for required CI checks (`stable`, `nightly`, and MSRV across Linux, macOS, and Windows) to pass and merge the pull request into `main` once authorized.

## 3. Publish and Tag `RELEASE_COMMIT`

Once authorized to publish, record the merged commit SHA as `RELEASE_COMMIT`. Both CI publishing and local tagging read the staged (undated) `[<crate>."<version>"]` entries in `changes/archive.toml` (verified against each crate's `Cargo.toml`) as their single source of truth; per-crate Git tags are pure history anchors and do not trigger CI workflows.

### Publish to crates.io via GitHub Actions OIDC (Recommended)

Verify the workflow against `RELEASE_COMMIT` in dry-run mode (`dry_run` defaults to `true`), then dispatch with `dry_run=false` and approve the `release` environment deployment:

```shell
gh workflow run release.yml --ref main -f commit="${RELEASE_COMMIT}" -f dry_run=true
gh workflow run release.yml --ref main -f commit="${RELEASE_COMMIT}" -f dry_run=false
```

`.github/workflows/release.yml` verifies that `commit` is an ancestor of `main`, checks `Cargo.lock`, runs `cargo x release publish --dry-run` across all staged crates using Cargo's native multi-package verification, then (after `release` environment approval) mints an OIDC token via `rust-lang/crates-io-auth-action` and runs `cargo x release publish`. Crates already live on crates.io are skipped automatically, so interrupted runs can be safely retried on the same `RELEASE_COMMIT`. Note that crates.io Trusted Publishing requires each crate to already exist on crates.io and list `fast/logforth` + `release.yml` + environment `release` as a trusted publisher (brand-new crates must publish their initial version manually once first).

### Sign and Push Per-Crate Git Tags (and Local Publish Fallback)

Check out the merged `RELEASE_COMMIT` on a clean working tree (or detached worktree) to sign and push `<crate>-v<version>` tags (or run `cargo x release publish` locally as a fallback):

```shell
git fetch origin main --tags
git checkout "${RELEASE_COMMIT}"
cargo x release
cargo x release tag --dry-run
cargo x release tag
```

- **`cargo x release publish`**: checks crates.io for already-published staged crates and publishes all remaining staged crates in a single native Cargo multi-package `cargo publish --registry crates-io --locked` call (handling DAG ordering and index waits automatically without touching Git tags).
- **`cargo x release tag`**: creates and verifies GPG-signed annotated `<crate>-v<version>` tags on `HEAD` (`git tag --sign` + `git verify-tag`, verifying any pre-existing local tag's signature and commit match `HEAD`) and pushes all staged tags via explicit refspecs (`git push --no-follow-tags origin refs/tags/<tag>:refs/tags/<tag>`).

After publication and tag push complete, open a follow-up pull request stamping the actual UTC release date onto the staged entries in `changes/archive.toml`:

```shell
cargo x release date [<YYYY-MM-DD>]
cargo x changelog check
cargo x lint
```
