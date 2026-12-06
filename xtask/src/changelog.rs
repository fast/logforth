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

use cargo_metadata::MetadataCommand;
use clap::Parser;
use clap::Subcommand;
use jiff::civil::Date;
use semver::Version;
use serde::Deserialize;

const ARCHIVE_HEADER: &str = "# Structured changelog archive for Logforth (after `v0.31.0`).\n# Browse with `cargo x changelog`; archive releases with `cargo x changelog archive`.\n";
const FOOTER: &str = "\nFor releases up to `v0.31.0`, see CHANGELOG-OLD.md.\n";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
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
    date: Option<String>,
}

type Versions = BTreeMap<Version, ReleaseBlock>;
type ArchiveMap = BTreeMap<String, Versions>;
type Fragments = BTreeMap<PathBuf, FragmentFile>;

fn publishable_crates(root: &Path) -> Result<BTreeMap<String, Version>, String> {
    let metadata = MetadataCommand::new()
        .manifest_path(root.join("Cargo.toml"))
        .no_deps()
        .exec()
        .map_err(|e| e.to_string())?;
    Ok(metadata
        .workspace_packages()
        .into_iter()
        .filter(|p| p.publish.as_ref().is_none_or(|r| !r.is_empty()))
        .map(|p| (p.name.to_string(), p.version.clone()))
        .collect())
}

fn short_crate_label(name: &str) -> &str {
    name.strip_prefix("logforth-").unwrap_or(name)
}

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
    crates: &BTreeMap<String, Version>,
    strict_pr_number: bool,
) -> Result<Fragments, String> {
    let dir = root.join("changes/unreleased");
    let mut fragments = BTreeMap::new();
    for item in fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let item = item.map_err(|e| e.to_string())?;
        let path = item.path();
        let name = item.file_name();
        let is_file = item
            .file_type()
            .map_err(|e| format!("{}: {e}", path.display()))?
            .is_file();
        if is_file && name.to_str().is_some_and(|s| s.starts_with('.')) {
            continue;
        }
        if !is_file {
            return Err(format!("expected a fragment file: {}", path.display()));
        }
        let Some(stem) = name
            .to_str()
            .and_then(|s| s.strip_suffix(".toml"))
            .filter(|s| !s.is_empty())
        else {
            return Err(format!("invalid fragment name: {}", path.display()));
        };
        if strict_pr_number
            && !stem
                .strip_prefix("pr-")
                .is_some_and(|s| !s.starts_with(['0', '+']) && s.parse::<u64>().is_ok())
        {
            return Err(format!(
                "{}: name the fragment changes/unreleased/pr-<number>.toml",
                path.display()
            ));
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
            if !crates.contains_key(name) {
                return Err(format!(
                    "{}: unknown publishable crate {name}",
                    path.display()
                ));
            }
        }
        fragment.crates.sort();
        for pair in fragment.crates.windows(2) {
            if pair[0] == pair[1] {
                return Err(format!("{}: duplicate crate {}", path.display(), pair[0]));
            }
        }
        fragments.insert(path, fragment);
    }
    Ok(fragments)
}

fn parse_date(raw: &str) -> Result<Date, String> {
    if raw.len() != 10 || raw.as_bytes()[4] != b'-' || raw.as_bytes()[7] != b'-' {
        return Err(format!("expected YYYY-MM-DD, found {raw}"));
    }
    raw.parse::<Date>()
        .map_err(|e| format!("invalid date {raw}: {e}"))
}

fn validate_archive(
    archive: &ArchiveMap,
    crates: &BTreeMap<String, Version>,
) -> Result<(), String> {
    for (name, versions) in archive {
        if !crates.contains_key(name) {
            return Err(format!("unknown publishable crate {name}"));
        }
        if versions.is_empty() {
            return Err(format!("{name} has no archived versions"));
        }
        let mut prev_date = None;
        for (idx, (ver, block)) in versions.iter().enumerate() {
            if !ver.pre.is_empty() || !ver.build.is_empty() {
                return Err(format!("{name}: expected a stable version, found {ver}"));
            }
            validate_changes(&block.changes).map_err(|e| format!("{name} v{ver}: {e}"))?;
            let Some(raw) = &block.date else {
                if idx + 1 < versions.len() {
                    return Err(format!(
                        "{name} v{ver} is missing a release date; only the latest version of each crate may omit date"
                    ));
                }
                continue;
            };
            let date = parse_date(raw).map_err(|e| format!("{name} v{ver}: {e}"))?;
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
        for (ver, block) in versions.iter().rev() {
            writeln!(out, "\n[{name}.\"{ver}\"]").unwrap();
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
    workspace_crates: &BTreeMap<String, Version>,
    crates: &[String],
) -> Result<(), String> {
    let mut releases = BTreeMap::new();
    for name in crates {
        let Some(version) = workspace_crates.get(name.as_str()) else {
            return Err(format!("unknown publishable crate {name}"));
        };
        if releases
            .insert(name.as_str(), (version, Vec::new()))
            .is_some()
        {
            return Err(format!("duplicate crate {name}"));
        }
        if !version.pre.is_empty() || !version.build.is_empty() {
            return Err(format!(
                "{name}: expected a stable version, found {version}"
            ));
        }
        if let Some(versions) = archive.get(name.as_str())
            && let Some((latest, block)) = versions.last_key_value()
        {
            if version == latest {
                return Err(format!(
                    "{name} v{version} is already archived in changes/archive.toml; bump {name}'s Cargo.toml version first"
                ));
            }
            if version < latest {
                return Err(format!(
                    "{name} Cargo.toml version {version} is older than archived v{latest}"
                ));
            }
            if block.date.is_none() {
                return Err(format!(
                    "{name} v{latest} is still missing a release date in changes/archive.toml"
                ));
            }
        }
    }
    let mut edits = Vec::new();
    for (path, fragment) in fragments {
        let targets = if fragment.workspace {
            workspace_crates.keys().cloned().collect()
        } else {
            fragment.crates
        };
        let mut remaining = Vec::new();
        let target_count = targets.len();
        for name in targets {
            if let Some((_, changes)) = releases.get_mut(name.as_str()) {
                changes.extend_from_slice(&fragment.changes);
            } else {
                remaining.push(name);
            }
        }
        if remaining.len() < target_count {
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
            ver.clone(),
            ReleaseBlock {
                changes,
                date: None,
            },
        );
    }
    validate_archive(&archive, workspace_crates)?;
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

fn render_entries(out: &mut String, mut entries: Vec<(Category, Option<&str>, &str)>) {
    entries.sort_by_key(|e| e.0);
    let mut heading = None;
    for (category, label, text) in entries {
        if heading != Some(category) {
            writeln!(out, "\n### {}\n", category.heading()).unwrap();
            heading = Some(category);
        }
        if let Some(label) = label {
            writeln!(out, "* **{label}**: {text}").unwrap();
        } else {
            writeln!(out, "* {text}").unwrap();
        }
    }
}

fn unreleased(fragments: &Fragments, crates: &BTreeMap<String, Version>) -> String {
    let mut out = String::from("# Unreleased\n");
    if fragments.is_empty() {
        out.push_str("\nNo unreleased changes.\n");
        return out;
    }
    let affected: BTreeSet<_> = fragments.values().flat_map(|f| &f.crates).collect();
    let all = fragments.values().any(|f| f.workspace);
    let names = crates
        .keys()
        .filter(|n| all || affected.contains(n))
        .map(|n| format!("`{n}`"))
        .collect::<Vec<_>>()
        .join(", ");
    writeln!(out, "\nAffected crates: {names}.").unwrap();
    let mut labeled_fragments = Vec::with_capacity(fragments.len());
    for fragment in fragments.values() {
        let label = if fragment.workspace {
            "workspace".to_owned()
        } else {
            fragment
                .crates
                .iter()
                .map(|name| short_crate_label(name))
                .collect::<Vec<_>>()
                .join(", ")
        };
        labeled_fragments.push((fragment, label));
    }
    labeled_fragments.sort_by(|(a, a_label), (b, b_label)| {
        (!a.workspace, a_label).cmp(&(!b.workspace, b_label))
    });
    let mut entries = Vec::new();
    for (fragment, label) in &labeled_fragments {
        for entry in &fragment.changes {
            entries.push((entry.category, Some(label.as_str()), entry.text.as_str()));
        }
    }
    render_entries(&mut out, entries);
    out
}

fn crate_history(
    crates: &BTreeMap<String, Version>,
    fragments: &Fragments,
    archive: &ArchiveMap,
    name: &str,
    from: Option<&Version>,
    to: Option<&Version>,
) -> Result<String, String> {
    if !crates.contains_key(name) {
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
            .flat_map(|f| {
                f.changes
                    .iter()
                    .map(|e| (e.category, None, e.text.as_str()))
            })
            .collect();
        if entries.is_empty() {
            out.push_str("\nNo unreleased changes.\n");
        } else {
            render_entries(&mut out, entries);
        }
    }
    if let Some(versions) = archive.get(name) {
        for (ver, block) in versions.iter().rev() {
            if from.is_some_and(|f| ver <= f) || to.is_some_and(|t| ver > t) {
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
                block
                    .changes
                    .iter()
                    .map(|e| (e.category, None, e.text.as_str()))
                    .collect(),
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
        #[arg(required = true, value_name = "CRATE")]
        crates: Vec<String>,
    },
}

impl CommandChangelog {
    pub fn run(self) {
        let root = Path::new(env!("CARGO_WORKSPACE_DIR"));
        match self.execute(root) {
            Ok(output) => print!("{output}"),
            Err(err) => {
                eprintln!("error: {err}");
                process::exit(1);
            }
        }
    }

    fn execute(self, root: &Path) -> Result<String, String> {
        match self.sub.unwrap_or(ChangelogSubcommand::Unreleased) {
            ChangelogSubcommand::Check => check(root)?,
            ChangelogSubcommand::Archive { crates } => archive_crates(root, &crates)?,
            sub => {
                let crates = publishable_crates(root)?;
                let fragments = load_fragments(root, &crates, false)?;
                let archive = load_archive(&root.join("changes/archive.toml"), &crates)?;
                if let ChangelogSubcommand::Crate { name, from, to } = sub {
                    return crate_history(
                        &crates,
                        &fragments,
                        &archive,
                        &name,
                        from.as_ref(),
                        to.as_ref(),
                    );
                }
                return Ok(unreleased(&fragments, &crates));
            }
        }
        Ok(String::new())
    }
}

fn load_archive(path: &Path, crates: &BTreeMap<String, Version>) -> Result<ArchiveMap, String> {
    let archive = read_toml(path)?;
    validate_archive(&archive, crates).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(archive)
}

pub fn check(root: &Path) -> Result<(), String> {
    let crates = publishable_crates(root)?;
    load_fragments(root, &crates, true)?;
    load_archive(&root.join("changes/archive.toml"), &crates)?;
    Ok(())
}

pub fn unreleased_fragment_count(root: &Path) -> Result<usize, String> {
    let crates = publishable_crates(root)?;
    Ok(load_fragments(root, &crates, false)?.len())
}

pub fn undated_releases(root: &Path) -> Result<BTreeMap<String, Version>, String> {
    let crates = publishable_crates(root)?;
    let archive = load_archive(&root.join("changes/archive.toml"), &crates)?;
    let mut undated = BTreeMap::new();
    for (name, versions) in archive {
        if let Some((version, block)) = versions.into_iter().next_back()
            && block.date.is_none()
        {
            undated.insert(name, version);
        }
    }
    Ok(undated)
}

pub fn archive_crates(root: &Path, crates: &[String]) -> Result<(), String> {
    let workspace = publishable_crates(root)?;
    let fragments = load_fragments(root, &workspace, true)?;
    let path = root.join("changes/archive.toml");
    let archive = load_archive(&path, &workspace)?;
    archive_release(&path, archive, fragments, &workspace, crates)
}

pub fn set_release_date(root: &Path, raw_date: &str) -> Result<Vec<(String, Version)>, String> {
    parse_date(raw_date)?;
    let crates = publishable_crates(root)?;
    let path = root.join("changes/archive.toml");
    let mut archive = load_archive(&path, &crates)?;
    let mut updated = Vec::new();
    for (name, versions) in &mut archive {
        for (version, block) in versions {
            if block.date.is_none() {
                block.date = Some(raw_date.to_owned());
                updated.push((name.clone(), version.clone()));
            }
        }
    }
    if updated.is_empty() {
        return Err("no undated releases in changes/archive.toml".into());
    }
    validate_archive(&archive, &crates)?;
    fs::write(&path, format_archive_toml(&archive))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(updated)
}
