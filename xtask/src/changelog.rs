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
use std::ops::Bound;
use std::path::Path;
use std::path::PathBuf;
use std::process;

use cargo_metadata::DependencyKind;
use cargo_metadata::MetadataCommand;
use clap::Parser;
use clap::Subcommand;
use jiff::civil::Date;
use semver::Version;
use serde::Deserialize;

const ARCHIVE_HEADER: &str = "# Structured changelog archive for Logforth (after `v0.31.0`).\n# Browse with `cargo x changelog`; updated by `cargo x release prepare` (do not edit by hand).\n";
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
    #[serde(default)]
    changes: Vec<ChangeEntry>,
    date: Option<String>,
    #[serde(default)]
    deps: BTreeMap<String, Version>,
}

type Versions = BTreeMap<Version, ReleaseBlock>;
type ArchiveMap = BTreeMap<String, Versions>;
type Fragments = BTreeMap<PathBuf, FragmentFile>;

pub struct PackageInfo {
    pub name: String,
    pub version: Version,
    pub manifest_path: PathBuf,
    pub dir: PathBuf,
    pub normal_deps: BTreeSet<String>,
}

impl PackageInfo {
    pub fn tag(&self) -> String {
        format!("{}-v{}", self.name, self.version)
    }
}

pub struct Workspace {
    pub ordered: Vec<PackageInfo>,
    pub dirs: Vec<PathBuf>,
    pub versions: BTreeMap<String, Version>,
    pub transitive_deps: BTreeMap<String, BTreeSet<String>>,
}

impl Workspace {
    pub fn load(root: &Path) -> Result<Self, String> {
        let metadata = MetadataCommand::new()
            .manifest_path(root.join("Cargo.toml"))
            .no_deps()
            .exec()
            .map_err(|e| e.to_string())?;
        let members = metadata.workspace_packages();
        let dirs = members
            .iter()
            .map(|pkg| pkg.manifest_path.parent().unwrap().as_std_path().to_owned())
            .collect();
        let packages: Vec<_> = members
            .into_iter()
            .filter(|pkg| pkg.publish.as_ref().is_none_or(|r| !r.is_empty()))
            .collect();
        let versions: BTreeMap<_, _> = packages
            .iter()
            .map(|pkg| (pkg.name.to_string(), pkg.version.clone()))
            .collect();
        let mut remaining = BTreeMap::new();
        for pkg in packages {
            let manifest_path = pkg.manifest_path.as_std_path();
            let dir = manifest_path
                .parent()
                .unwrap()
                .strip_prefix(metadata.workspace_root.as_std_path())
                .map_err(|e| format!("{}: {e}", manifest_path.display()))?;
            remaining.insert(
                pkg.name.to_string(),
                PackageInfo {
                    name: pkg.name.to_string(),
                    version: pkg.version.clone(),
                    manifest_path: manifest_path.to_owned(),
                    dir: dir.to_owned(),
                    normal_deps: pkg
                        .dependencies
                        .iter()
                        .filter(|dep| {
                            dep.kind == DependencyKind::Normal && versions.contains_key(&dep.name)
                        })
                        .map(|dep| dep.name.clone())
                        .collect(),
                },
            );
        }

        let mut ordered = Vec::new();
        let mut transitive_deps: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        while !remaining.is_empty() {
            let wave: Vec<_> = remaining
                .extract_if(.., |_, pkg| {
                    pkg.normal_deps
                        .iter()
                        .all(|dep| transitive_deps.contains_key(dep))
                })
                .collect();
            if wave.is_empty() {
                let names = remaining.into_keys().collect::<Vec<_>>().join(", ");
                return Err(format!("normal dependency cycle among crates: {names}"));
            }
            for (name, pkg) in wave {
                let mut deps = pkg.normal_deps.clone();
                for dep in &pkg.normal_deps {
                    deps.extend(transitive_deps[dep].iter().cloned());
                }
                transitive_deps.insert(name, deps);
                ordered.push(pkg);
            }
        }
        Ok(Self {
            ordered,
            dirs,
            versions,
            transitive_deps,
        })
    }
}

fn short_crate_label(name: &str) -> &str {
    name.strip_prefix("logforth-").unwrap_or(name)
}

fn validate_changes(changes: &[ChangeEntry]) -> Result<(), String> {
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

fn load_fragments(root: &Path, crates: &BTreeMap<String, Version>) -> Result<Fragments, String> {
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
        if !name
            .to_str()
            .and_then(|s| s.strip_suffix(".toml"))
            .and_then(|stem| stem.split_at_checked(10))
            .is_some_and(|(date, rest)| {
                parse_date(date).is_ok() && rest.strip_prefix('-').is_some_and(|t| !t.is_empty())
            })
        {
            return Err(format!(
                "expected <YYYY-MM-DD>-<topic>.toml fragment name: {}",
                path.display()
            ));
        }
        let mut fragment: FragmentFile = read_toml(&path)?;
        if fragment.changes.is_empty() {
            return Err(format!("{}: expected at least one change", path.display()));
        }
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

pub fn parse_date(raw: &str) -> Result<Date, String> {
    Date::strptime("%Y-%m-%d", raw)
        .ok()
        .filter(|d| d.to_string() == raw)
        .ok_or_else(|| format!("expected YYYY-MM-DD date, found {raw:?}"))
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
        let mut prev_deps: Option<&BTreeMap<String, Version>> = None;
        for (idx, (ver, block)) in versions.iter().enumerate() {
            if !ver.pre.is_empty() || !ver.build.is_empty() {
                return Err(format!("{name}: expected a stable version, found {ver}"));
            }
            if block.changes.is_empty() && block.deps.is_empty() {
                return Err(format!(
                    "{name} v{ver}: expected at least one change or component dependency update"
                ));
            }
            for (dep, dep_ver) in &block.deps {
                if dep == name || !crates.contains_key(dep) {
                    return Err(format!("{name} v{ver}: invalid component dependency {dep}"));
                }
                if !dep_ver.pre.is_empty() || !dep_ver.build.is_empty() {
                    return Err(format!(
                        "{name} v{ver}: expected a stable version for {dep}, found {dep_ver}"
                    ));
                }
                if let Some(prev_ver) = prev_deps.and_then(|deps| deps.get(dep))
                    && dep_ver < prev_ver
                {
                    return Err(format!(
                        "{name} v{ver}: dependency {dep} regressed from {prev_ver} to {dep_ver}"
                    ));
                }
            }
            prev_deps = Some(&block.deps);
            validate_changes(&block.changes).map_err(|e| format!("{name} v{ver}: {e}"))?;
            if let Some(raw) = &block.date {
                let date = parse_date(raw).map_err(|e| format!("{name} v{ver}: {e}"))?;
                if prev_date.is_some_and(|prev| prev > date) {
                    return Err(format!("{name} v{ver}: release dates are out of order"));
                }
                prev_date = Some(date);
            } else if idx + 1 < versions.len() {
                return Err(format!(
                    "{name} v{ver} is missing a release date; only the latest version of each crate may omit date"
                ));
            }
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
            if !block.changes.is_empty() {
                write_array(
                    &mut out,
                    "changes",
                    block.changes.iter().map(format_inline_change).collect(),
                );
            }
            if let Some(date) = &block.date {
                writeln!(out, "date = {}", quoted(date)).unwrap();
            }
            if !block.deps.is_empty() {
                let items: Vec<_> = block
                    .deps
                    .iter()
                    .map(|(dep, ver)| format!("{dep} = {}", quoted(&ver.to_string())))
                    .collect();
                let inline = format!("deps = {{ {} }}", items.join(", "));
                if inline.chars().count() <= 80 {
                    writeln!(out, "{inline}").unwrap();
                } else {
                    writeln!(out, "\n[{name}.\"{ver}\".deps]").unwrap();
                    for item in items {
                        writeln!(out, "{item}").unwrap();
                    }
                }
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

pub fn settle_release(
    workspace: &Workspace,
    root: &Path,
    plan: &BTreeMap<String, Version>,
) -> Result<(), String> {
    let archive_path = root.join("changes/archive.toml");
    let mut archive = load_archive(&archive_path, &workspace.versions)?;
    if archive
        .values()
        .flat_map(|versions| versions.values())
        .any(|block| block.date.is_none())
    {
        return Err("staged releases are still pending in changes/archive.toml; publish, tag, and run `cargo x release date` before preparing another release".into());
    }
    let fragments = load_fragments(root, &workspace.versions)?;
    let mut effective_versions = workspace.versions.clone();
    effective_versions.extend(plan.clone());
    let mut releases = BTreeMap::new();
    for (name, ver) in plan {
        if let Some((latest, _)) = archive
            .get(name)
            .and_then(|versions| versions.last_key_value())
            && ver <= latest
        {
            return Err(format!(
                "{name} v{ver} must be newer than archived v{latest}"
            ));
        }
        releases.insert(name, (ver, Vec::new()));
    }
    let mut edits = Vec::new();
    for (path, fragment) in fragments {
        let targets = if fragment.workspace {
            workspace.versions.keys().cloned().collect()
        } else {
            fragment.crates
        };
        let mut remaining = Vec::new();
        let target_count = targets.len();
        for name in targets {
            if let Some((_, changes)) = releases.get_mut(&name) {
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
        let deps = workspace.transitive_deps[name]
            .iter()
            .map(|dep| (dep.clone(), effective_versions[dep].clone()))
            .collect();
        changes.sort_by_key(|e| e.category);
        archive.entry(name.to_owned()).or_default().insert(
            ver.clone(),
            ReleaseBlock {
                changes,
                date: None,
                deps,
            },
        );
    }
    for (name, ver) in plan {
        let versions = &archive[name];
        let block = &versions[ver];
        let previous = versions.iter().rev().nth(1).map(|(_, block)| &block.deps);
        if block.changes.is_empty()
            && component_changes(&archive, block, previous)
                .next()
                .is_none()
        {
            return Err(format!(
                "{name} v{ver} has no matching unreleased changes or updated component changes"
            ));
        }
    }
    validate_archive(&archive, &workspace.versions)?;
    fs::write(&archive_path, format_archive_toml(&archive))
        .map_err(|e| format!("{}: {e}", archive_path.display()))?;
    for (path, contents) in edits {
        match contents {
            Some(text) => fs::write(&path, text),
            None => fs::remove_file(&path),
        }
        .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

pub fn record_release_date(
    workspace: &Workspace,
    root: &Path,
    date: Date,
) -> Result<Vec<(String, Version)>, String> {
    let archive_path = root.join("changes/archive.toml");
    let mut archive = load_archive(&archive_path, &workspace.versions)?;
    let mut updated = Vec::new();
    for (name, versions) in &mut archive {
        for (ver, block) in versions {
            if block.date.is_none() {
                block.date = Some(date.to_string());
                updated.push((name.clone(), ver.clone()));
            }
        }
    }
    if updated.is_empty() {
        return Err("no staged releases without a date in changes/archive.toml".into());
    }
    validate_archive(&archive, &workspace.versions)?;
    fs::write(&archive_path, format_archive_toml(&archive))
        .map_err(|e| format!("{}: {e}", archive_path.display()))?;
    Ok(updated)
}

pub fn staged_releases(
    workspace: &Workspace,
    root: &Path,
) -> Result<BTreeMap<String, Version>, String> {
    let archive = load_archive(&root.join("changes/archive.toml"), &workspace.versions)?;
    let mut staged = BTreeMap::new();
    for (name, versions) in archive {
        if let Some((version, _)) = versions.into_iter().find(|(_, block)| block.date.is_none()) {
            staged.insert(name, version);
        }
    }
    Ok(staged)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ChangeImpact {
    Patch,
    Minor,
    Breaking,
}

pub fn unreleased_impacts(
    workspace: &Workspace,
    root: &Path,
) -> Result<BTreeMap<String, ChangeImpact>, String> {
    let mut impacts = BTreeMap::new();
    for fragment in load_fragments(root, &workspace.versions)?.into_values() {
        let impact = fragment
            .changes
            .iter()
            .map(|change| match change.category {
                Category::Breaking => ChangeImpact::Breaking,
                Category::Feature | Category::Notable => ChangeImpact::Minor,
                Category::Improvement | Category::Performance | Category::Fix => {
                    ChangeImpact::Patch
                }
            })
            .max()
            .expect("validated fragments have changes");
        let mut merge = |name: &String| {
            let current = impacts.entry(name.clone()).or_insert(impact);
            *current = impact.max(*current);
        };
        if fragment.workspace {
            workspace.versions.keys().for_each(merge);
        } else {
            for name in &fragment.crates {
                merge(name);
            }
        }
    }
    Ok(impacts)
}

fn render_entries(
    out: &mut String,
    mut entries: Vec<(Category, Option<String>, &str)>,
    direct_label: Option<&str>,
) {
    entries.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    let mut heading = None;
    for (category, label, text) in entries {
        if heading != Some(category) {
            writeln!(out, "\n### {}\n", category.heading()).unwrap();
            heading = Some(category);
        }
        if let Some(label) = label.as_deref().or(direct_label) {
            writeln!(out, "* [{label}] {text}").unwrap();
        } else {
            writeln!(out, "* {text}").unwrap();
        }
    }
}

fn list(fragments: &Fragments, archive: &ArchiveMap) -> String {
    let mut out = String::new();
    if fragments.is_empty() {
        out.push_str("Unreleased: none\n");
    } else {
        let count = fragments.len();
        let unit = if count == 1 { "fragment" } else { "fragments" };
        if fragments.values().any(|fragment| fragment.workspace) {
            writeln!(out, "Unreleased: {count} {unit} (workspace)").unwrap();
        } else {
            let names: BTreeSet<&str> = fragments
                .values()
                .flat_map(|f| f.crates.iter().map(String::as_str))
                .collect();
            let names = names.into_iter().collect::<Vec<_>>().join(", ");
            writeln!(out, "Unreleased: {count} {unit} ({names})").unwrap();
        }
    }

    out.push('\n');
    if archive.is_empty() {
        out.push_str("No archived releases.\n");
    } else {
        struct Row<'a> {
            name: &'a str,
            latest_date: Option<&'a str>,
            latest: &'a str,
            versions: String,
        }

        let mut rows = Vec::new();
        for (name, versions) in archive {
            let (_, latest_block) = versions
                .last_key_value()
                .expect("validated archive crate has versions");
            let latest_date = latest_block.date.as_deref();
            rows.push(Row {
                name,
                latest_date,
                latest: latest_date.unwrap_or("staged"),
                versions: versions
                    .keys()
                    .rev()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", "),
            });
        }
        rows.sort_by_key(|r| {
            (
                r.latest_date.is_some(),
                std::cmp::Reverse(r.latest_date),
                r.name,
            )
        });
        let nw = rows
            .iter()
            .map(|r| r.name.len())
            .max()
            .unwrap_or(0)
            .max("Crate".len());
        let dw = rows
            .iter()
            .map(|r| r.latest.len())
            .max()
            .unwrap_or(0)
            .max("Latest".len());
        writeln!(out, "{:<nw$}  {:<dw$}  Versions", "Crate", "Latest").unwrap();
        for row in rows {
            writeln!(
                out,
                "{:<nw$}  {:<dw$}  {}",
                row.name, row.latest, row.versions
            )
            .unwrap();
        }
    }

    out.push_str("\nBrowse:\n  cargo x changelog unreleased\n  cargo x changelog crate <crate> [--from <version>] [--to <version>]\n");
    out.push_str(FOOTER);
    out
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
    let mut entries = Vec::new();
    for fragment in fragments.values() {
        let label = if fragment.workspace {
            None
        } else {
            Some(
                fragment
                    .crates
                    .iter()
                    .map(|name| short_crate_label(name))
                    .collect::<Vec<_>>()
                    .join(", "),
            )
        };
        for entry in &fragment.changes {
            entries.push((entry.category, label.clone(), entry.text.as_str()));
        }
    }
    render_entries(&mut out, entries, Some("workspace"));
    out
}

fn component_changes<'a>(
    archive: &'a ArchiveMap,
    block: &'a ReleaseBlock,
    previous: Option<&'a BTreeMap<String, Version>>,
) -> impl Iterator<Item = (&'a str, &'a ChangeEntry)> {
    block.deps.iter().flat_map(move |(dep, new)| {
        let old = previous.and_then(|deps| deps.get(dep));
        let versions = archive.get(dep).filter(|_| old.is_none_or(|old| old < new));
        let lower = old.map_or(Bound::Unbounded, Bound::Excluded);
        versions
            .into_iter()
            .flat_map(move |versions| versions.range((lower, Bound::Included(new))))
            .flat_map(move |(_, block)| {
                block
                    .changes
                    .iter()
                    .map(move |entry| (short_crate_label(dep), entry))
            })
    })
}

fn crate_history(
    workspace: &Workspace,
    fragments: &Fragments,
    archive: &ArchiveMap,
    name: &str,
    from: Option<&Version>,
    to: Option<&Version>,
) -> Result<String, String> {
    let comp_deps = workspace
        .transitive_deps
        .get(name)
        .ok_or_else(|| format!("unknown publishable crate {name}"))?;
    if let (Some(f), Some(t)) = (from, to)
        && f >= t
    {
        return Err(format!("expected --from ({f}) to be less than --to ({t})"));
    }
    let mut out = format!("# {name}\n");
    if to.is_none() {
        out.push_str("\n## Unreleased\n");
        let mut entries = Vec::new();
        for fragment in fragments.values() {
            let label = if fragment.workspace || fragment.crates.iter().any(|c| c == name) {
                None
            } else {
                let matched: Vec<_> = fragment
                    .crates
                    .iter()
                    .filter(|c| comp_deps.contains(c.as_str()))
                    .map(|c| short_crate_label(c))
                    .collect();
                if matched.is_empty() {
                    continue;
                }
                Some(matched.join(", "))
            };
            entries.extend(
                fragment
                    .changes
                    .iter()
                    .map(|e| (e.category, label.clone(), e.text.as_str())),
            );
        }
        if entries.is_empty() {
            out.push_str("\nNo unreleased changes.\n");
        } else {
            render_entries(&mut out, entries, None);
        }
    }
    if let Some(versions) = archive.get(name) {
        let ver_list: Vec<_> = versions.iter().collect();
        for idx in (0..ver_list.len()).rev() {
            let (ver, block) = ver_list[idx];
            if from.is_some_and(|f| ver <= f) || to.is_some_and(|t| ver > t) {
                continue;
            }
            writeln!(
                out,
                "\n## v{ver} ({})",
                block.date.as_deref().unwrap_or("staged")
            )
            .unwrap();
            let previous = idx.checked_sub(1).map(|i| &ver_list[i].1.deps);
            let mut entries = Vec::new();
            let mut direct_seen = BTreeSet::new();
            for e in &block.changes {
                entries.push((e.category, None, e.text.as_str()));
                direct_seen.insert((e.category, e.text.as_str()));
            }
            let mut labels = BTreeMap::new();
            let mut order = Vec::new();
            for (label, e) in component_changes(archive, block, previous) {
                let key = (e.category, e.text.as_str());
                if direct_seen.contains(&key) {
                    continue;
                }
                let group = labels.entry(key).or_insert_with(BTreeSet::new);
                if group.is_empty() {
                    order.push(key);
                }
                group.insert(label);
            }
            for key in order {
                let label = labels[&key].iter().copied().collect::<Vec<_>>().join(", ");
                entries.push((key.0, Some(label), key.1));
            }
            render_entries(&mut out, entries, None);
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
    /// List available changelogs.
    List,
    /// Validate unreleased fragments and the changelog archive.
    Check,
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
        let crates = Workspace::load(root)?;
        let fragments = load_fragments(root, &crates.versions)?;
        match self.sub.unwrap_or(ChangelogSubcommand::List) {
            ChangelogSubcommand::List => {
                let archive = load_archive(&root.join("changes/archive.toml"), &crates.versions)?;
                Ok(list(&fragments, &archive))
            }
            ChangelogSubcommand::Check => {
                load_archive(&root.join("changes/archive.toml"), &crates.versions)?;
                Ok(String::new())
            }
            ChangelogSubcommand::Unreleased => Ok(unreleased(&fragments, &crates.versions)),
            ChangelogSubcommand::Crate { name, from, to } => {
                let archive = load_archive(&root.join("changes/archive.toml"), &crates.versions)?;
                crate_history(
                    &crates,
                    &fragments,
                    &archive,
                    &name,
                    from.as_ref(),
                    to.as_ref(),
                )
            }
        }
    }
}

fn load_archive(path: &Path, crates: &BTreeMap<String, Version>) -> Result<ArchiveMap, String> {
    let archive = read_toml(path)?;
    validate_archive(&archive, crates).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(archive)
}

pub fn unreleased_count(workspace: &Workspace, root: &Path) -> Result<usize, String> {
    Ok(load_fragments(root, &workspace.versions)?.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_orders_releases() {
        let archive = toml::from_str(
            r#"
            [pending."0.6.0"]
            date = "2026-11-01"
            [pending."0.6.1"]
            date = "2026-12-01"
            [pending."0.7.0"]
            [beta."1.0.0"]
            date = "2026-12-08"
            [alpha."2.0.0"]
            date = "2026-12-08"
            [aardvark."3.0.0"]
            date = "2026-11-30"
            "#,
        )
        .unwrap();
        let output = list(&Fragments::new(), &archive);
        assert_eq!(
            output.split("\n\n").nth(1).unwrap(),
            "Crate     Latest      Versions\n\
             pending   staged      0.7.0, 0.6.1, 0.6.0\n\
             alpha     2026-12-08  2.0.0\n\
             beta      2026-12-08  1.0.0\n\
             aardvark  2026-11-30  3.0.0"
        );
    }

    #[test]
    fn list_summarizes_unreleased_scope() {
        let archive = ArchiveMap::new();
        let mut fragments = Fragments::new();
        let empty = list(&fragments, &archive);
        assert!(empty.starts_with("Unreleased: none\n\nNo archived releases.\n"));

        for (path, scope, expected) in [
            ("one", "crates = ['beta']", "1 fragment (beta)"),
            (
                "two",
                "crates = ['alpha', 'beta']",
                "2 fragments (alpha, beta)",
            ),
            ("three", "workspace = true", "3 fragments (workspace)"),
        ] {
            let fragment = toml::from_str(&format!("changes = []\n{scope}")).unwrap();
            fragments.insert(PathBuf::from(path), fragment);
            assert_eq!(
                list(&fragments, &archive).lines().next().unwrap(),
                format!("Unreleased: {expected}")
            );
        }
    }
}
