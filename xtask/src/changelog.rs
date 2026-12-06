// Copyright 2024 FastLabs Developers
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::process;

use clap::Parser;
use clap::Subcommand;
use jiff::civil::Date;
use semver::Version;
use serde::Deserialize;
use serde::Serialize;

use crate::workspace::Workspace;
use crate::workspace::short_crate_label;

const ARCHIVE_HEADER: &str = "# Structured changelog archive for Logforth (`v0.32.0` and later).\n# Browse with `cargo x changelog`; archive releases with `cargo x changelog archive`.\n";
const FOOTER: &str = "\nFor releases up to `v0.31.0`, see CHANGELOG-OLD.md.\n";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Category {
    Breaking,
    Notable,
    Feature,
    Improvement,
    Performance,
    Fix,
}

impl Category {
    fn as_str(self) -> &'static str {
        match self {
            Self::Breaking => "breaking",
            Self::Notable => "notable",
            Self::Feature => "feature",
            Self::Improvement => "improvement",
            Self::Performance => "performance",
            Self::Fix => "fix",
        }
    }

    fn heading(self) -> &'static str {
        match self {
            Self::Breaking => "Breaking changes",
            Self::Notable => "Notable changes",
            Self::Feature => "New features",
            Self::Improvement => "Improvements",
            Self::Performance => "Performance improvements",
            Self::Fix => "Bug fixes",
        }
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangeEntry {
    category: Category,
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FragmentFile {
    changes: Vec<ChangeEntry>,
    #[serde(default)]
    crates: Vec<String>,
    #[serde(default)]
    workspace: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleaseBlock {
    changes: Vec<ChangeEntry>,
    #[serde(default)]
    date: Option<String>,
}

type Versions = BTreeMap<String, ReleaseBlock>;
type ArchiveMap = BTreeMap<String, Versions>;
type Fragments = BTreeMap<PathBuf, FragmentFile>;

fn validate_changes(changes: &[ChangeEntry]) -> Result<(), String> {
    if changes.is_empty() {
        return Err("expected at least one change".into());
    }
    for entry in changes {
        let text = &entry.text;
        if text.is_empty()
            || text.trim() != text
            || text.contains(['\n', '\r'])
            || text.starts_with("* ")
            || text.starts_with("- ")
        {
            return Err(format!(
                "expected trimmed single-line change text without a bullet: {text:?}"
            ));
        }
    }
    Ok(())
}

fn load_fragments(
    root: &Path,
    ws: &Workspace,
    strict_pr_number: bool,
) -> Result<Fragments, String> {
    let dir = root.join("changes/unreleased");
    let mut fragments = BTreeMap::new();
    for item in fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let item = item.map_err(|e| e.to_string())?;
        let path = item.path();
        let name = item.file_name();
        if !item.file_type().map_err(|e| e.to_string())?.is_file() {
            return Err(format!("expected a fragment file: {}", path.display()));
        }
        if name == ".gitkeep" {
            continue;
        }
        let stem = name
            .to_str()
            .and_then(|s| s.strip_suffix(".toml"))
            .unwrap_or("");
        if strict_pr_number {
            if !stem.strip_prefix("pr-").is_some_and(|s| {
                s.bytes().all(|c| c.is_ascii_digit()) && s.bytes().any(|c| c != b'0')
            }) {
                return Err(format!(
                    "{}: name the fragment changes/unreleased/pr-<number>.toml",
                    path.display()
                ));
            }
        } else if !stem.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        }) {
            return Err(format!("invalid fragment name: {}", path.display()));
        }
        let mut fragment: FragmentFile = read_toml(&path)?;
        validate_changes(&fragment.changes).map_err(|e| format!("{}: {e}", path.display()))?;
        if fragment.workspace != fragment.crates.is_empty() {
            return Err(format!(
                "{}: specify either workspace = true or a nonempty crates list",
                path.display()
            ));
        }
        for name in &fragment.crates {
            if !ws.contains(name) {
                return Err(format!(
                    "{}: unknown publishable crate {name}",
                    path.display()
                ));
            }
        }
        fragment.crates.sort_by_key(|n| ws.sort_key(n).0);
        for pair in fragment.crates.windows(2) {
            if pair[0] == pair[1] {
                return Err(format!("{}: duplicate crate {}", path.display(), pair[0]));
            }
        }
        fragments.insert(path, fragment);
    }
    Ok(fragments)
}

fn stable_version(raw: &str) -> Result<Version, String> {
    let version = Version::parse(raw).map_err(|e| format!("invalid version {raw}: {e}"))?;
    if !version.pre.is_empty() || !version.build.is_empty() {
        return Err(format!("expected a stable version, found {raw}"));
    }
    Ok(version)
}

fn sorted_versions(versions: &Versions) -> Result<Vec<(Version, &ReleaseBlock)>, String> {
    let mut blocks = Vec::with_capacity(versions.len());
    for (raw, block) in versions {
        blocks.push((stable_version(raw)?, block));
    }
    blocks.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Ok(blocks)
}

fn validate_archive(archive: &ArchiveMap) -> Result<(), String> {
    for (name, versions) in archive {
        if versions.is_empty() {
            return Err(format!("{name} has no archived versions"));
        }
        let mut prev_date = None;
        for (idx, (ver, block)) in sorted_versions(versions)?.into_iter().enumerate() {
            validate_changes(&block.changes).map_err(|e| format!("{name} v{ver}: {e}"))?;
            let Some(raw) = &block.date else {
                if idx + 1 < versions.len() {
                    return Err(format!(
                        "{name} v{ver} is missing a release date; only the latest version of each crate may omit date"
                    ));
                }
                continue;
            };
            if raw.len() != 10 || raw.as_bytes()[4] != b'-' || raw.as_bytes()[7] != b'-' {
                return Err(format!("{name} v{ver}: expected YYYY-MM-DD, found {raw}"));
            }
            let date: Date = raw
                .parse()
                .map_err(|e| format!("{name} v{ver}: invalid date {raw}: {e}"))?;
            if prev_date.is_some_and(|prev| prev > date) {
                return Err(format!("{name} v{ver}: release dates are out of order"));
            }
            prev_date = Some(date);
        }
    }
    Ok(())
}

fn quoted(value: &str) -> String {
    toml::Value::String(value.to_owned()).to_string()
}

fn format_inline_change(entry: &ChangeEntry) -> String {
    format!(
        "{{ category = {}, text = {} }}",
        quoted(entry.category.as_str()),
        quoted(&entry.text)
    )
}

fn write_array(out: &mut String, key: &str, items: Vec<String>) {
    let line = format!("{key} = [{}]", items.join(", "));
    if line.chars().count() <= 80 {
        writeln!(out, "{line}").unwrap();
    } else {
        writeln!(out, "{key} = [").unwrap();
        for item in items {
            writeln!(out, "  {item},").unwrap();
        }
        out.push_str("]\n");
    }
}

fn format_archive_toml(archive: &ArchiveMap) -> String {
    let mut out = ARCHIVE_HEADER.to_owned();
    for (name, versions) in archive {
        let key = if !name.is_empty()
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        {
            name.clone()
        } else {
            quoted(name)
        };
        for (ver, block) in sorted_versions(versions)
            .expect("validated archive versions")
            .into_iter()
            .rev()
        {
            writeln!(out, "\n[{key}.\"{ver}\"]").unwrap();
            write_array(
                &mut out,
                "changes",
                block.changes.iter().map(format_inline_change).collect(),
            );
            if let Some(date) = &block.date {
                writeln!(out, "date = {}", quoted(date)).unwrap();
            }
        }
    }
    out
}

fn format_fragment_toml(changes: &[ChangeEntry], crates: &[String]) -> String {
    let mut out = String::new();
    write_array(
        &mut out,
        "changes",
        changes.iter().map(format_inline_change).collect(),
    );
    write_array(
        &mut out,
        "crates",
        crates.iter().map(|n| quoted(n)).collect(),
    );
    out
}

fn read_toml<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let contents = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    toml::from_str(&contents).map_err(|e| format!("{}: {e}", path.display()))
}

fn archive_release(
    path: &Path,
    mut archive: ArchiveMap,
    fragments: Fragments,
    ws: &Workspace,
    specs: &[String],
) -> Result<(), String> {
    let mut releases = BTreeMap::new();
    for spec in specs {
        let (name, raw) = spec
            .split_once('=')
            .ok_or_else(|| format!("expected CRATE=VERSION, found {spec}"))?;
        if !ws.contains(name) {
            return Err(format!("unknown publishable crate {name}"));
        }
        let version = stable_version(raw)?;
        if let Some(versions) = archive.get(name)
            && let Some((latest, block)) = sorted_versions(versions)?.pop()
        {
            if version <= latest {
                return Err(format!("{name} v{version} must be newer than v{latest}"));
            }
            if block.date.is_none() {
                return Err(format!(
                    "{name} v{latest} is still missing a release date in changes/archive.toml"
                ));
            }
        }
        if releases.insert(name, (version, Vec::new())).is_some() {
            return Err(format!("duplicate crate {name}"));
        }
    }
    let mut edits = Vec::new();
    for (path, fragment) in fragments {
        let targets = if fragment.workspace {
            ws.packages_in_order()
        } else {
            &fragment.crates
        };
        let mut remaining = Vec::new();
        for name in targets {
            if let Some((_, changes)) = releases.get_mut(name.as_str()) {
                changes.extend_from_slice(&fragment.changes);
            } else {
                remaining.push(name.clone());
            }
        }
        if remaining.len() < targets.len() {
            let contents = (!remaining.is_empty())
                .then(|| format_fragment_toml(&fragment.changes, &remaining));
            edits.push((path, contents));
        }
    }
    for (name, (ver, mut changes)) in releases {
        if changes.is_empty() {
            return Err(format!(
                "{name} v{ver} has no matching unreleased changes to archive"
            ));
        }
        changes.sort_by_key(|e| e.category);
        archive.entry(name.to_owned()).or_default().insert(
            ver.to_string(),
            ReleaseBlock {
                changes,
                date: None,
            },
        );
    }
    validate_archive(&archive)?;
    fs::write(path, format_archive_toml(&archive))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    for (path, contents) in edits {
        match contents {
            Some(text) => fs::write(&path, text),
            None => fs::remove_file(&path),
        }
        .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

fn render_entries(out: &mut String, ws: &Workspace, mut entries: Vec<(&ChangeEntry, &[String])>) {
    entries.sort_by_key(|(entry, names)| (entry.category, names.first().map(|n| ws.sort_key(n))));
    let mut heading = None;
    for (entry, names) in entries {
        if heading != Some(entry.category) {
            writeln!(out, "\n### {}\n", entry.category.heading()).unwrap();
            heading = Some(entry.category);
        }
        if names.is_empty() {
            writeln!(out, "* {}", entry.text).unwrap();
        } else {
            let labels = names
                .iter()
                .map(|n| short_crate_label(n))
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(out, "* **{labels}**: {}", entry.text).unwrap();
        }
    }
}

fn unreleased(fragments: &Fragments, ws: &Workspace) -> String {
    let mut out = String::from("# Unreleased\n");
    if fragments.is_empty() {
        out.push_str("\nNo unreleased changes.\n");
        return out;
    }
    let affected: BTreeSet<_> = fragments.values().flat_map(|f| &f.crates).collect();
    let all = fragments.values().any(|f| f.workspace);
    let names = ws
        .packages_in_order()
        .iter()
        .filter(|n| all || affected.contains(n))
        .map(|n| format!("`{n}`"))
        .collect::<Vec<_>>()
        .join(", ");
    writeln!(out, "\nAffected crates: {names}.").unwrap();
    let entries = fragments
        .values()
        .flat_map(|f| f.changes.iter().map(|e| (e, f.crates.as_slice())))
        .collect();
    render_entries(&mut out, ws, entries);
    out
}

fn crate_history(
    ws: &Workspace,
    fragments: &Fragments,
    archive: &ArchiveMap,
    name: &str,
    from: Option<&Version>,
    to: Option<&Version>,
) -> Result<String, String> {
    if !ws.contains(name) && !archive.contains_key(name) {
        return Err(format!("unknown publishable crate {name}"));
    }
    if let (Some(f), Some(t)) = (from, to)
        && f >= t
    {
        return Err(format!("expected --from ({f}) to be less than --to ({t})"));
    }
    let mut out = format!("# {name}\n");
    if to.is_none() {
        out.push_str("\n## Unreleased\n");
        let entries: Vec<_> = fragments
            .values()
            .filter(|f| f.workspace || f.crates.iter().any(|c| c == name))
            .flat_map(|f| f.changes.iter().map(|e| (e, [].as_slice())))
            .collect();
        if entries.is_empty() {
            out.push_str("\nNo unreleased changes.\n");
        } else {
            render_entries(&mut out, ws, entries);
        }
    }
    if let Some(versions) = archive.get(name) {
        for (ver, block) in sorted_versions(versions)?.into_iter().rev() {
            if from.is_some_and(|f| &ver <= f) || to.is_some_and(|t| &ver > t) {
                continue;
            }
            writeln!(
                out,
                "\n## v{ver} ({})",
                block.date.as_deref().unwrap_or("unreleased")
            )
            .unwrap();
            render_entries(
                &mut out,
                ws,
                block.changes.iter().map(|e| (e, [].as_slice())).collect(),
            );
            if from.is_none() && to.is_none() {
                break;
            }
        }
    }
    out.push_str(FOOTER);
    Ok(out)
}

#[derive(Parser)]
pub struct CommandChangelog {
    #[command(subcommand)]
    sub: Option<ChangelogSubcommand>,
}

#[derive(Subcommand)]
enum ChangelogSubcommand {
    /// Browse pending changes.
    Unreleased,
    /// Browse a crate's versions in (from, to].
    Crate {
        #[arg(value_name = "CRATE")]
        name: String,
        #[arg(long, value_name = "VERSION")]
        from: Option<Version>,
        #[arg(long, value_name = "VERSION")]
        to: Option<Version>,
    },
    /// Validate the fragments and release archive.
    Check,
    /// Archive a release and settle its pending changes.
    Archive {
        #[arg(required = true, value_name = "CRATE=VERSION")]
        specs: Vec<String>,
    },
}

impl CommandChangelog {
    pub fn run(self) {
        let root = Path::new(env!("CARGO_WORKSPACE_DIR"));
        match Workspace::load(root).and_then(|ws| self.execute(root, &ws)) {
            Ok(output) => print!("{output}"),
            Err(err) => {
                eprintln!("error: {err}");
                process::exit(1);
            }
        }
    }

    fn execute(self, root: &Path, ws: &Workspace) -> Result<String, String> {
        let sub = self.sub.unwrap_or(ChangelogSubcommand::Unreleased);
        let archive_path = root.join("changes/archive.toml");
        let strict = matches!(
            sub,
            ChangelogSubcommand::Check | ChangelogSubcommand::Archive { .. }
        );
        let fragments = load_fragments(root, ws, strict)?;
        let archive = read_toml(&archive_path)?;
        validate_archive(&archive).map_err(|e| format!("{}: {e}", archive_path.display()))?;
        match sub {
            ChangelogSubcommand::Unreleased => Ok(unreleased(&fragments, ws)),
            ChangelogSubcommand::Crate { name, from, to } => {
                crate_history(ws, &fragments, &archive, &name, from.as_ref(), to.as_ref())
            }
            ChangelogSubcommand::Check => Ok(String::new()),
            ChangelogSubcommand::Archive { specs } => {
                archive_release(&archive_path, archive, fragments, ws, &specs)?;
                Ok(String::new())
            }
        }
    }
}
