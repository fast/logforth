# Changelog

Changes after `v0.31.0` are maintained as structured TOML records under [`changes/`](changes) (`changes/unreleased/<YYYY-MM-DD>-<topic>.toml` for pending changes and [`changes/archive.toml`](changes/archive.toml) for published crate releases) rather than a single flat Markdown file across independently versioned crates.

Browse the changelog locally with `cargo x changelog`:

```shell
cargo x changelog                                               # List available changelogs
cargo x changelog unreleased                                    # View pending unreleased changes
cargo x changelog crate <crate>                                 # View unreleased and latest release for <crate>
cargo x changelog crate <crate> --from <version>                # View changes for <crate> after <version>
cargo x changelog crate <crate> --from <version> --to <version> # View changes for <crate> in (<from>, <to>]
```

For historical release notes up to `v0.31.0`, see [CHANGELOG-OLD.md](CHANGELOG-OLD.md).
