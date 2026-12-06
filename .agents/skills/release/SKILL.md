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

Create a single release-preparation branch and pull request (`chore: prepare for releasing <target>`) updating:

1. **Manifests and lockfile**: Update `version` in each bumped `<crate>/Cargo.toml` and matching `version` entries under `[workspace.dependencies]` in root `Cargo.toml` (leaving unchanged crates at their existing versions), then refresh `Cargo.lock` with `cargo check --workspace --all-targets --all-features`.
2. **Versioned `docs.rs` links and badges**: Update hardcoded `https://docs.rs/<crate>/<version>/...` URLs (and the MSRV badge and prose in root `README.md` if `rust-version` changed) for every crate whose version changed:
   - Root `README.md` (`logforth` links when `logforth` bumps, plus component reference links at the bottom of `README.md` for bumped crates).
   - `bridges/log/src/lib.rs` (`https://docs.rs/logforth/<version>/...` rustdoc links when `logforth` bumps).
   - `<crate>/README.md` files (each bumped crate's own `docs.rs` links, plus cross-crate `docs.rs` links pointing at bumped crates).
3. **Structured changelog archive**: After updating `Cargo.toml` versions, settle matching unreleased fragments into `[<crate>."<version>"]` blocks in `changes/archive.toml` without a release date (reading `<version>` from each crate's `Cargo.toml`, ensuring every bumped crate has at least one user-facing or dependency-upgrade entry, and preserving unshipped crates on cross-crate fragments for future releases) and review each crate's section per `AGENTS.md` (if the release branch is later rebased onto new `main` commits before merging, re-check `cargo x changelog unreleased` and fold any newly landed fragments for bumped crates into their undated `[<crate>."<version>"]` blocks):
   ```shell
   cargo x changelog archive <crate> ...
   cargo x changelog crate <crate>
   ```

Run the full repository validation suite locally before opening or updating the pull request:

```shell
cargo x lint
cargo x changelog check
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

For each crate scheduled for publication, inspect its packaged file manifest to confirm `README.md` and expected source files are present with no stray files:

```shell
cargo package --list --locked --package <crate>
```

When a release bumps only leaf crates whose workspace dependencies are already published on crates.io, also run `cargo publish --dry-run --locked --package <crate>`. When both an upstream workspace crate (such as `logforth-core` or `logforth-layout-json`) and a downstream crate (such as `logforth` or an appender carrying a versioned `logforth-layout-json` dev-dependency) bump in the same release, live-registry `--dry-run` on the downstream crate cannot resolve the unpublished upstream version until the upstream crate is uploaded; run `--dry-run` right after its upstream dependencies finish publishing.

If any check fails, land the fix through a new reviewed pull request on `main` and advance `RELEASE_COMMIT` before publishing or tagging.

## 4. Publish Updated Crates in Topological Order

Once authorized to publish, upload **only** crates whose `(name, version)` in `Cargo.toml` is not yet published on crates.io, proceeding strictly tier by tier from the detached `RELEASE_COMMIT` checkout:

1. **Tier 1 (Standalone libraries)**: `logforth-logfmt`, `logforth-syslog`
2. **Tier 2 (Core)**: `logforth-core`
3. **Tier 3 (Peripheral extensions)**: Publish `logforth-layout-json` before `logforth-append-file` and `logforth-append-opentelemetry` (which carry versioned `logforth-layout-json` dev-dependencies), along with `logforth-append-async`, `logforth-append-fastrace`, `logforth-append-journald`, `logforth-append-syslog`, `logforth-bridge-log`, `logforth-diagnostic-fastrace`, `logforth-diagnostic-task-local`, `logforth-filter-rustlog`, `logforth-layout-google-cloud-logging`, `logforth-layout-logfmt`, and `logforth-layout-text`
4. **Tier 4 (Umbrella facade)**: `logforth`

For each crate in order, check crates.io before publishing so reruns after rate limits or transient network errors remain idempotent:

```shell
if cargo info "<crate>@<version>" --registry crates-io >/dev/null 2>&1; then
  printf 'skipping %s@%s (already published)\n' "<crate>" "<version>"
else
  cargo publish --locked --package "<crate>"
fi
```

## 5. Tag Published Crates and Record the Release Date

Create GPG-signed annotated Git tags on `RELEASE_COMMIT` **strictly for the crates published in this release**:

```shell
test "$(git rev-parse HEAD)" = "${RELEASE_COMMIT}"
git tag --sign "<crate>-v<version>" --message "chore: Release <crate> version <version>" "${RELEASE_COMMIT}"
git verify-tag "<crate>-v<version>"
```

Never re-tag or move tags for crates whose versions did not change in this release; each crate's latest `<crate>-v<version>` tag must continue pointing to the commit that shipped that version.

After verifying every new tag signature and target commit (`test "$(git rev-parse "<tag>^{commit}")" = "${RELEASE_COMMIT}"`), push the new tags to `origin`:

```shell
git push origin <tag>...
```

Confirm crates.io availability (`cargo info <crate>@<version> --registry crates-io`) and docs.rs builds for the published crates, remove the temporary detached worktree (`git worktree remove "${RELEASE_DIR}/checkout" && rm -rf "${RELEASE_DIR}"`), and open a follow-up pull request adding `date = "YYYY-MM-DD"` (actual UTC publication date) to each published `[<crate>."<version>"]` block in `changes/archive.toml` (verifying formatting and validity with `cargo x lint` and `cargo x changelog check`).
