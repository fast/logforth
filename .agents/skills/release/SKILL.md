---
name: release
description: Prepare, verify, publish, and tag a Logforth partial or workspace-wide multi-crate release on crates.io, keeping manifests, documentation links, changelogs, and signed Git tags aligned on a single release commit.
---

# Release

Use this skill when planning, preparing, verifying, or publishing a Logforth release.

## Core Invariants

- **Four-tier publishable DAG**: Logforth publishes 18 crates across four dependency tiers (`libs/*` -> `logforth-core` -> peripheral `0.x` crates -> `logforth` facade; workspace-only `examples`, `tests-integration`, and `xtask` are never published).
- **Partial releases by default**: Bump and publish only crates with user-observable changes or SemVer-propagated dependency updates rather than bumping the entire workspace in lockstep, unless `logforth-core` itself introduces a breaking change or a workspace-wide MSRV increase applies. Do not bump `logforth` solely to create a changelog heading when releasing underlying or standalone crates compatibly.
- **Single frozen `RELEASE_COMMIT`**: Prepare all version bumps, documentation updates, `Cargo.lock` refreshes, and undated structured release entries in one reviewed pull request merged to `main`; never generate per-crate version-bump commits directly on `main`.
- **Three-component caret bounds without `=`**: Keep `version = "X.Y.Z"` caret requirements in `[workspace.dependencies]` (never exact `=X.Y.Z` pins on stable releases), and raise external library dependency floors in `[workspace.dependencies]` only when Logforth requires a newly added upstream API or bug fix.
- **Explicit authorization for irreversible steps**: Preparing branches, running checks, and drafting pull requests are safe, whereas `cargo publish` and pushing Git tags are irreversible and require explicit maintainer authorization.

## 1. Scope the Release and Choose Target Versions

Sync `origin/main` and existing tags before inspecting diffs and pending fragments:

```shell
git fetch origin main --tags
git status --short --branch
cargo x changelog
cargo x release prepare
```

Compare each candidate crate against its own latest `<crate>-v<version>` tag (`git log <crate>-v<prev>..origin/main -- <crate_dir>`) alongside `changes/unreleased/*.toml`, then choose target `CRATE=VERSION` pairs using pre-`1.0` SemVer (`0.x` minor for breaking changes, patch for compatible features or fixes) and Rust [RFC 1105](https://rust-lang.github.io/rfcs/1105-api-evolution.html) public-dependency rules:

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

Preview the explicit release plan and topological publish order before mutating files:

```shell
cargo x release prepare <crate>=<version> ...
```

## 2. Prepare the Release Pull Request

Create a single release-preparation branch and pull request (`chore: prepare for releasing <target>`) and apply the release plan:

```shell
cargo x release prepare <crate>=<version> ... --apply
```

`cargo x release prepare ... --apply` updates:

1. **Manifests and lockfile**: Updates `version` in each bumped `<crate>/Cargo.toml` and matching entries under `[workspace.dependencies]` in root `Cargo.toml` (leaving unchanged crates untouched), then runs `cargo update --workspace` to refresh `Cargo.lock`.
2. **Versioned `docs.rs` links and MSRV badges**: Rewrites `https://docs.rs/<crate>/<old_version>/...` URLs across tracked `README.md`, `<crate>/README.md`, and `.rs` files (and syncs the MSRV badge and prose in root `README.md` with `rust-version`).
3. **Structured release ledger and `CHANGELOG.md`**: Consumes matching `changes/unreleased/*.toml` fragments into a new undated `[[release]]` entry at the top of `changes/releases.toml` (preserving unrelated fragments for future releases) and regenerates root `CHANGELOG.md`. Review the generated `changes/releases.toml` and `CHANGELOG.md` diff against each crate's latest release tag per `AGENTS.md` to ensure cohesive, user-facing entries.

Run the full repository validation suite locally before opening or updating the pull request:

```shell
cargo x lint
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
cargo x check
cargo x test
RUSTUP_TOOLCHAIN=<msrv> cargo x check
RUSTUP_TOOLCHAIN=<msrv> cargo x test
```

For each crate scheduled for publication, inspect its packaged file manifest to confirm `README.md` and expected source files are present with no stray files:

```shell
cargo package --list --locked --package <crate>
```

When a release bumps only leaf crates whose workspace dependencies are already published on crates.io, also run `cargo publish --dry-run --locked --package <crate>`. When both an upstream workspace crate (such as `logforth-core` or `logforth-layout-json`) and a downstream crate (such as `logforth` or an appender with a versioned `logforth-layout-json` dev-dependency) bump in the same release, live-registry `--dry-run` on the downstream crate cannot resolve the unpublished upstream version until the upstream crate is uploaded; run `--dry-run` right after its upstream dependencies finish publishing.

If any check fails, land the fix through a new reviewed pull request on `main` and advance `RELEASE_COMMIT` before publishing or tagging.

## 4. Publish Updated Crates in Topological Order

Once authorized to publish, upload **only** crates whose `(name, version)` in `Cargo.toml` is not yet published on crates.io, proceeding strictly in the topological publish order printed by `cargo x release prepare` from the detached `RELEASE_COMMIT` checkout:

1. **Tier 1 (Standalone libraries)**: `logforth-logfmt`, `logforth-syslog`
2. **Tier 2 (Core)**: `logforth-core`
3. **Tier 3 (Peripheral extensions)**: Publish `logforth-layout-json` before `logforth-append-file` and `logforth-append-opentelemetry` (which carry versioned `logforth-layout-json` dev-dependencies); publish remaining bumped peripheral crates in deterministic order.
4. **Tier 4 (Umbrella facade)**: `logforth`

For each crate in topological order, check crates.io before publishing so reruns after rate limits or transient network errors remain idempotent:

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

Confirm crates.io availability (`cargo info <crate>@<version> --registry crates-io`) and docs.rs builds for the published crates, remove the temporary detached worktree (`git worktree remove "${RELEASE_DIR}/checkout" && rm -rf "${RELEASE_DIR}"`), and open a follow-up pull request setting `date = "YYYY-MM-DD"` (actual UTC publication date) on the new `[[release]]` record in `changes/releases.toml` and regenerating `CHANGELOG.md` with `cargo x changelog --write`.
