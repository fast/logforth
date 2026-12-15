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

use std::cmp::Reverse;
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
        if versions.is_empty() {
            return Err(format!("{name} has no archived versions"));
        }
        let mut prev_date = None;
        let mut prev_deps: Option<&BTreeMap<String, Version>> = None;
        for (idx, (ver, block)) in versions.iter().enumerate() {
            if block.date.is_none() && !crates.contains_key(name) {
                return Err(format!(
                    "retired crate {name} v{ver} cannot have a staged release"
                ));
            }
            if !ver.pre.is_empty() || !ver.build.is_empty() {
                return Err(format!("{name}: expected a stable version, found {ver}"));
            }
            if block.changes.is_empty() && block.deps.is_empty() {
                return Err(format!(
                    "{name} v{ver}: expected at least one change or component dependency update"
                ));
            }
            for (dep, dep_ver) in &block.deps {
                if dep == name || !(crates.contains_key(dep) || archive.contains_key(dep)) {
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

pub struct Archive {
    path: PathBuf,
    entries: ArchiveMap,
}

impl Archive {
    pub fn load(root: &Path, workspace: &Workspace) -> Result<Self, String> {
        let path = root.join("changes/archive.toml");
        let entries = read_toml(&path)?;
        validate_archive(&entries, &workspace.versions)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Self { path, entries })
    }

    pub fn staged_releases(&self) -> BTreeMap<String, Version> {
        let mut staged = BTreeMap::new();
        for (name, versions) in &self.entries {
            if let Some((version, _)) = versions.iter().find(|(_, block)| block.date.is_none()) {
                staged.insert(name.clone(), version.clone());
            }
        }
        staged
    }

    pub fn latest_archived_deps(&self) -> BTreeMap<String, BTreeMap<String, Version>> {
        let mut deps = BTreeMap::new();
        for (name, versions) in &self.entries {
            if let Some(block) = versions.values().rfind(|block| block.date.is_some()) {
                deps.insert(name.clone(), block.deps.clone());
            }
        }
        deps
    }

    pub fn settle_release(
        &mut self,
        workspace: &Workspace,
        unreleased: Unreleased,
        plan: &BTreeMap<String, Version>,
    ) -> Result<(), String> {
        if self
            .entries
            .values()
            .flat_map(|versions| versions.values())
            .any(|block| block.date.is_none())
        {
            return Err("staged releases are still pending in changes/archive.toml; publish, tag, and run `cargo x release date` before preparing another release".into());
        }
        let mut effective_versions = workspace.versions.clone();
        effective_versions.extend(plan.clone());
        let mut releases = BTreeMap::new();
        for (name, ver) in plan {
            if let Some((latest, _)) = self
                .entries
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
        for (path, fragment) in unreleased.fragments {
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
            self.entries.entry(name.to_owned()).or_default().insert(
                ver.clone(),
                ReleaseBlock {
                    changes,
                    date: None,
                    deps,
                },
            );
        }
        for (name, ver) in plan {
            let versions = &self.entries[name];
            let block = &versions[ver];
            let previous = versions.iter().rev().nth(1).map(|(_, block)| &block.deps);
            if block.changes.is_empty()
                && component_changes(&self.entries, block, previous)
                    .next()
                    .is_none()
            {
                return Err(format!(
                    "{name} v{ver} has no matching unreleased changes or updated component changes"
                ));
            }
        }
        validate_archive(&self.entries, &workspace.versions)?;
        fs::write(&self.path, format_archive_toml(&self.entries))
            .map_err(|e| format!("{}: {e}", self.path.display()))?;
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
        &mut self,
        workspace: &Workspace,
        date: Date,
    ) -> Result<Vec<(String, Version)>, String> {
        let mut updated = Vec::new();
        for (name, versions) in &mut self.entries {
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
        validate_archive(&self.entries, &workspace.versions)?;
        fs::write(&self.path, format_archive_toml(&self.entries))
            .map_err(|e| format!("{}: {e}", self.path.display()))?;
        Ok(updated)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ChangeImpact {
    Patch,
    Minor,
    Breaking,
}

pub struct Unreleased {
    fragments: Fragments,
}

impl Unreleased {
    pub fn load(root: &Path, workspace: &Workspace) -> Result<Self, String> {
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
                    parse_date(date).is_ok()
                        && rest.strip_prefix('-').is_some_and(|t| !t.is_empty())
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
                if !workspace.versions.contains_key(name) {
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
        Ok(Self { fragments })
    }

    pub fn count(&self) -> usize {
        self.fragments.len()
    }

    pub fn impacts(&self, workspace: &Workspace) -> BTreeMap<String, ChangeImpact> {
        let mut impacts = BTreeMap::new();
        for fragment in self.fragments.values() {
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
        impacts
    }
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
            version: &'a Version,
            version_str: String,
            date: Option<&'a str>,
        }

        let mut rows = Vec::new();
        for (name, versions) in archive {
            for (version, block) in versions {
                rows.push(Row {
                    name,
                    version,
                    version_str: version.to_string(),
                    date: block.date.as_deref(),
                });
            }
        }
        rows.sort_by_key(|r| {
            (
                r.date.is_some(),
                Reverse(r.date),
                r.name,
                Reverse(r.version),
            )
        });
        let nw = rows
            .iter()
            .map(|r| r.name.len())
            .max()
            .unwrap_or(0)
            .max("Crate".len());
        let vw = rows
            .iter()
            .map(|r| r.version_str.len())
            .max()
            .unwrap_or(0)
            .max("Version".len());
        writeln!(out, "{:<nw$}  {:<vw$}  Date", "Crate", "Version").unwrap();
        for row in rows {
            writeln!(
                out,
                "{:<nw$}  {:<vw$}  {}",
                row.name,
                row.version_str,
                row.date.unwrap_or("staged")
            )
            .unwrap();
        }
    }

    out.push_str("\nBrowse:\n  cargo x changelog unreleased\n  cargo x changelog crate <crate> [--from <version>] [--to <version>]\n");
    out.push_str(FOOTER);
    out
}

fn render_unreleased(fragments: &Fragments, crates: &BTreeMap<String, Version>) -> String {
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
    let comp_deps = workspace.transitive_deps.get(name);
    if comp_deps.is_none() && !archive.contains_key(name) {
        return Err(format!("unknown publishable crate {name}"));
    }
    if let (Some(f), Some(t)) = (from, to)
        && f >= t
    {
        return Err(format!("expected --from ({f}) to be less than --to ({t})"));
    }
    let mut out = format!("# {name}\n");
    if to.is_none()
        && let Some(comp_deps) = comp_deps
    {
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
    sub: ChangelogSubcommand,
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
        let unreleased = Unreleased::load(root, &crates)?;
        match self.sub {
            ChangelogSubcommand::List => {
                let archive = Archive::load(root, &crates)?;
                Ok(list(&unreleased.fragments, &archive.entries))
            }
            ChangelogSubcommand::Check => {
                Archive::load(root, &crates)?;
                Ok(String::new())
            }
            ChangelogSubcommand::Unreleased => {
                Ok(render_unreleased(&unreleased.fragments, &crates.versions))
            }
            ChangelogSubcommand::Crate { name, from, to } => {
                let archive = Archive::load(root, &crates)?;
                crate_history(
                    &crates,
                    &unreleased.fragments,
                    &archive.entries,
                    &name,
                    from.as_ref(),
                    to.as_ref(),
                )
            }
        }
    }
}
