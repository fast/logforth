# Changelog

Changes after `v0.31.0` are maintained as structured TOML records under [`changes/`](changes) (`changes/unreleased/` for pending changes and [`changes/archive.toml`](changes/archive.toml) for published releases) rather than a single flat Markdown file across independently versioned crates.

Browse the changelog locally with `cargo x changelog`:

```shell
cargo x changelog                                # View pending unreleased changes
cargo x changelog log                            # Browse release batches chronologically
cargo x changelog crate <crate>                  # View release history for a single crate
cargo x changelog crate <crate> --from <version> # View changes for <crate> after <version>
```

For historical release notes up to `v0.31.0`, see [CHANGELOG-OLD.md](CHANGELOG-OLD.md).
