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
use std::process::Command;
use std::process::Stdio;

use cargo_metadata::DependencyKind;
use cargo_metadata::MetadataCommand;
use clap::Parser;
use clap::Subcommand;
use semver::Version;
use semver::VersionReq;
use serde::Deserialize;

use crate::changelog;
use crate::changelog::ChangeImpact;

#[derive(Parser)]
pub struct CommandRelease {
    #[command(subcommand)]
    sub: Option<ReleaseSubcommand>,
}

#[derive(Subcommand)]
enum ReleaseSubcommand {
    /// Show publish order and current release state.
    Status,
    /// Generate an editable release plan TOML from unreleased fragments, git history, and DAG
    /// rules.
    Plan {
        #[arg(long, short = 'o', value_name = "PLAN_TOML")]
        output: Option<PathBuf>,
    },
    /// Apply a release plan TOML: settle changelogs, bump versions and docs.rs links, and update
    /// Cargo.lock.
    Prepare {
        #[arg(value_name = "PLAN_TOML")]
        plan: PathBuf,
    },
    /// Reconcile crates.io releases, signed local tags, and origin tags in dependency order.
    Publish {
        #[arg(long)]
        dry_run: bool,
        #[arg(long, value_name = "PLAN_TOML")]
        plan: Option<PathBuf>,
    },
    /// Record the UTC release date in changes/archive.toml for staged releases.
    Date {
        #[arg(value_name = "YYYY-MM-DD")]
        date: Option<String>,
    },
}

impl CommandRelease {
    pub fn run(self) {
        match self.execute(Path::new(env!("CARGO_WORKSPACE_DIR"))) {
            Ok(output) => print!("{output}"),
            Err(err) => {
                eprintln!("error: {err}");
                process::exit(1);
            }
        }
    }

    fn execute(self, root: &Path) -> Result<String, String> {
        let sub = self.sub.unwrap_or(ReleaseSubcommand::Status);
        let (ordered, dirs) = workspace(root)?;
        let tags = git_tags(root)?;
        if tags.is_empty() {
            return Err("no git tags found; run `git fetch --tags`".into());
        }
        let pending: Vec<_> = ordered
            .iter()
            .filter(|p| !tags.contains(&p.tag()))
            .collect();
        match sub {
            ReleaseSubcommand::Status => status(root, &ordered, &tags, &pending),
            ReleaseSubcommand::Prepare { plan } => prepare(root, &ordered, &dirs, &tags, &plan),
            ReleaseSubcommand::Plan { output } => plan(root, &ordered, &tags, output.as_deref()),
            ReleaseSubcommand::Publish { dry_run, plan } => {
                publish(root, &ordered, dry_run, plan.as_deref())
            }
            ReleaseSubcommand::Date { date } => {
                if !pending.is_empty() {
                    return Err("pending crates have not been published and tagged yet; run `cargo x release publish` first".into());
                }
                let date = match date {
                    Some(raw) => changelog::parse_date(&raw)?,
                    None => jiff::Timestamp::now()
                        .to_zoned_datetime(jiff::tz::TimeZone::UTC)
                        .date(),
                };
                let updated = changelog::record_release_date(root, date)?;
                let names = updated
                    .into_iter()
                    .map(|(name, ver)| format!("{name} v{ver}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                Ok(format!("Recorded {date} for {names}.\n"))
            }
        }
    }
}

struct PackageInfo {
    name: String,
    version: Version,
    manifest_path: PathBuf,
    dir: PathBuf,
    normal_deps: BTreeSet<String>,
    publish_deps: BTreeSet<String>,
}

impl PackageInfo {
    fn tag(&self) -> String {
        format!("{}-v{}", self.name, self.version)
    }
}

fn workspace(root: &Path) -> Result<(Vec<PackageInfo>, Vec<PathBuf>), String> {
    let metadata = MetadataCommand::new()
        .manifest_path(root.join("Cargo.toml"))
        .no_deps()
        .exec()
        .map_err(|e| e.to_string())?;
    let members = metadata.workspace_packages();
    let dirs = members
        .iter()
        .map(|p| p.manifest_path.parent().unwrap().as_std_path().to_owned())
        .collect();
    let publishable: BTreeSet<_> = members
        .iter()
        .filter(|p| p.publish.as_ref().is_none_or(|r| !r.is_empty()))
        .map(|p| p.name.to_string())
        .collect();
    let mut remaining = BTreeMap::new();
    for p in members {
        let name = p.name.to_string();
        if !publishable.contains(&name) {
            continue;
        }
        let deps = p
            .dependencies
            .iter()
            .filter(|d| publishable.contains(&d.name));
        let pkg = PackageInfo {
            name: name.clone(),
            version: p.version.clone(),
            manifest_path: p.manifest_path.clone().into_std_path_buf(),
            dir: p
                .manifest_path
                .parent()
                .unwrap()
                .as_std_path()
                .strip_prefix(root)
                .map_err(|e| format!("{}: {e}", p.manifest_path))?
                .to_owned(),
            normal_deps: deps
                .clone()
                .filter(|d| d.kind == DependencyKind::Normal)
                .map(|d| d.name.clone())
                .collect(),
            publish_deps: deps
                .filter(|d| d.req != VersionReq::STAR)
                .map(|d| d.name.clone())
                .collect(),
        };
        remaining.insert(name, pkg);
    }
    let mut ordered = Vec::new();
    let mut satisfied = BTreeSet::new();
    while !remaining.is_empty() {
        let wave: Vec<_> = remaining
            .extract_if(.., |_, p| p.publish_deps.is_subset(&satisfied))
            .collect();
        if wave.is_empty() {
            let names = remaining.into_keys().collect::<Vec<_>>().join(", ");
            return Err(format!("publish dependency cycle among crates: {names}"));
        }
        for (name, pkg) in wave {
            satisfied.insert(name);
            ordered.push(pkg);
        }
    }
    Ok((ordered, dirs))
}

fn git_output(root: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .map_err(|e| format!("git {}: {e}", args.join(" ")))?;
    if !output.status.success() {
        return Err(format!(
            "git {} ({}): {}",
            args.join(" "),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .trim_end_matches(['\r', '\n'])
        .to_owned())
}

fn git_tags(root: &Path) -> Result<BTreeSet<String>, String> {
    Ok(git_output(root, &["tag", "--list"])?
        .lines()
        .map(str::to_owned)
        .collect())
}

fn latest_crate_tag(tags: &BTreeSet<String>, name: &str) -> Option<Version> {
    let prefix = format!("{name}-v");
    tags.iter()
        .filter_map(|tag| tag.strip_prefix(&prefix)?.parse::<Version>().ok())
        .filter(|v| v.pre.is_empty() && v.build.is_empty())
        .max()
}

fn ensure_clean_worktree(root: &Path) -> Result<(), String> {
    if !git_output(root, &["status", "--porcelain"])?.is_empty() {
        return Err("working tree has uncommitted changes; commit or stash them first".into());
    }
    Ok(())
}

fn is_published_on_crates_io(name: &str, version: &Version) -> Result<bool, String> {
    let output = Command::new("cargo")
        .args([
            "info",
            &format!("{name}@{version}"),
            "--registry",
            "crates-io",
        ])
        .current_dir(std::env::temp_dir())
        .output()
        .map_err(|e| format!("failed to query crates.io for {name}@{version}: {e}"))?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    if output.status.success() {
        Ok(true)
    } else if stderr.contains("could not find") {
        Ok(false)
    } else {
        Err(format!(
            "failed to query crates.io for {name}@{version}: {}",
            stderr.trim()
        ))
    }
}

fn status(
    root: &Path,
    ordered: &[PackageInfo],
    tags: &BTreeSet<String>,
    pending: &[&PackageInfo],
) -> Result<String, String> {
    let rows: Vec<_> = ordered
        .iter()
        .map(|p| {
            let latest = latest_crate_tag(tags, &p.name);
            let state = if tags.contains(&p.tag()) {
                "released"
            } else {
                "pending publish & tag"
            };
            let latest = latest.map_or_else(|| "none".to_owned(), |v| format!("v{v}"));
            (&p.name, p.version.to_string(), latest, state)
        })
        .collect();
    let nw = rows.iter().map(|r| r.0.len()).max().unwrap_or(0).max(5);
    let vw = rows.iter().map(|r| r.1.len()).max().unwrap_or(0).max(7);
    let tw = rows.iter().map(|r| r.2.len()).max().unwrap_or(0).max(10);
    let mut out = format!(
        "{:>3}  {:nw$}  {:vw$}  {:tw$}  State\n",
        "#", "Crate", "Version", "Latest tag"
    );
    for (i, (name, ver, latest, state)) in rows.into_iter().enumerate() {
        writeln!(
            out,
            "{:>3}  {name:nw$}  {ver:vw$}  {latest:tw$}  {state}",
            i + 1
        )
        .unwrap();
    }
    if pending.is_empty() {
        writeln!(
            out,
            "\nNo pending crate releases. Unreleased fragments: {}.",
            changelog::unreleased_count(root)?
        )
        .unwrap();
    } else {
        let names: Vec<_> = pending
            .iter()
            .map(|p| format!("{}@{}", p.name, p.version))
            .collect();
        writeln!(
            out,
            "\nPending release ({} crates): {}",
            names.len(),
            names.join(", ")
        )
        .unwrap();
    }
    Ok(out)
}

type Bumps = BTreeMap<String, (Version, Version)>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleasePlan {
    date: Option<String>,
    crates: BTreeMap<String, Version>,
}

impl ReleasePlan {
    fn read(path: &Path) -> Result<Self, String> {
        toml::from_str(&read_text(path)?).map_err(|e| format!("{}: {e}", path.display()))
    }
}

struct PlannedCrate {
    version: Version,
    impact: Option<ChangeImpact>,
    reasons: Vec<String>,
}

fn bump_version(ver: &Version, impact: ChangeImpact) -> Version {
    match (ver.major, impact) {
        (0, ChangeImpact::Breaking) | (1.., ChangeImpact::Minor) => {
            Version::new(ver.major, ver.minor + 1, 0)
        }
        (1.., ChangeImpact::Breaking) => Version::new(ver.major + 1, 0, 0),
        _ => Version::new(ver.major, ver.minor, ver.patch + 1),
    }
}

fn compute_release_plan(
    ordered: &[PackageInfo],
    tags: &BTreeSet<String>,
    impacts: &BTreeMap<String, ChangeImpact>,
) -> BTreeMap<String, PlannedCrate> {
    let mut planned = BTreeMap::new();
    for pkg in ordered {
        if latest_crate_tag(tags, &pkg.name).is_none() {
            planned.insert(
                pkg.name.clone(),
                PlannedCrate {
                    version: pkg.version.clone(),
                    impact: None,
                    reasons: vec!["unreleased crate".into()],
                },
            );
            continue;
        }
        let mut impact = impacts.get(&pkg.name).copied();
        let mut reasons = Vec::new();
        if let Some(direct) = impact {
            reasons.push(
                if direct == ChangeImpact::Breaking {
                    "fragment (breaking)"
                } else {
                    "fragment (compatible)"
                }
                .into(),
            );
        }
        let mut breaking_deps = Vec::new();
        for dep in &pkg.normal_deps {
            if planned.get(dep).and_then(|p| p.impact) != Some(ChangeImpact::Breaking) {
                continue;
            }
            let propagated = if dep == "logforth-logfmt" && pkg.name == "logforth-layout-logfmt" {
                reasons.push("propagated from logforth-logfmt (private breaking)".into());
                ChangeImpact::Patch
            } else {
                breaking_deps.push(dep.as_str());
                ChangeImpact::Breaking
            };
            impact = impact.max(Some(propagated));
        }
        if breaking_deps.len() > 3 {
            let first = if breaking_deps.contains(&"logforth-core") {
                "logforth-core"
            } else {
                breaking_deps[0]
            };
            reasons.push(format!(
                "propagated from {first} (+{} more)",
                breaking_deps.len() - 1
            ));
        } else if !breaking_deps.is_empty() {
            reasons.push(format!("propagated from {}", breaking_deps.join(", ")));
        }
        if let Some(impact) = impact {
            planned.insert(
                pkg.name.clone(),
                PlannedCrate {
                    version: bump_version(&pkg.version, impact),
                    impact: Some(impact),
                    reasons,
                },
            );
        }
    }
    planned
}

fn normalize_docs_links(line: &str) -> String {
    let mut normalized = String::new();
    let mut start = 0;
    for (at, prefix) in line.match_indices("https://docs.rs/") {
        let path = &line[at + prefix.len()..];
        if let Some((name, rest)) = path.split_once('/')
            && !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            && let Some((version, _)) = rest.split_once('/')
            && Version::parse(version).is_ok()
        {
            let offset = at + prefix.len() + name.len() + 1;
            normalized.push_str(&line[start..offset]);
            normalized.push_str("<VER>");
            start = offset + version.len();
        }
    }
    normalized.push_str(&line[start..]);
    normalized
}

fn is_docs_rs_only_diff(diff: &str) -> bool {
    let mut in_hunk = false;
    let mut changed = false;
    let mut removed = Vec::new();
    let mut added = Vec::new();
    let mut lines = diff.lines().peekable();
    while let Some(line) = lines.next() {
        if line.starts_with("@@ ") || line.starts_with("diff --git ") {
            if removed != added {
                return false;
            }
            removed.clear();
            added.clear();
            in_hunk = line.starts_with("@@ ");
        } else if in_hunk && line.starts_with(['-', '+']) {
            let mut text = normalize_docs_links(&line[1..]);
            if lines.next_if_eq(&"\\ No newline at end of file").is_none() {
                text.push('\n');
            }
            if line.starts_with('-') {
                removed.push(text);
            } else {
                added.push(text);
            }
            changed = true;
        } else if !(line.starts_with("index ")
            || line.starts_with("--- ")
            || line.starts_with("+++ "))
        {
            return false;
        }
    }
    changed && removed == added
}

fn plan(
    root: &Path,
    ordered: &[PackageInfo],
    tags: &BTreeSet<String>,
    output: Option<&Path>,
) -> Result<String, String> {
    let planned = compute_release_plan(ordered, tags, &changelog::unreleased_impacts(root)?);
    let mut draft = String::from(
        "# Heuristic release draft. Review and edit the versions before running\n# cargo x release prepare <plan.toml>.\n\n[crates]\n",
    );
    for (name, item) in &planned {
        writeln!(
            draft,
            "{name} = \"{}\" # {}",
            item.version,
            item.reasons.join(", ")
        )
        .unwrap();
    }
    let compatible = planned
        .values()
        .any(|p| matches!(p.impact, Some(ChangeImpact::Patch | ChangeImpact::Minor)));
    for pkg in ordered {
        if planned.contains_key(&pkg.name) {
            continue;
        }
        let mut notes = Vec::new();
        if pkg.name == "logforth" && compatible {
            notes.push("optional: uncomment to raise facade dependency floors".to_owned());
        }
        let prev = latest_crate_tag(tags, &pkg.name).expect("unreleased crates are planned");
        let range = format!("{}-v{prev}..HEAD", pkg.name);
        let dir = pkg.dir.to_str().expect("Cargo metadata paths are UTF-8");
        let paths = git_output(root, &["diff", "--name-only", &range, "--", dir])?;
        if !paths.is_empty() {
            let reason = if paths
                .lines()
                .all(|p| p == "README.md" || p.ends_with("/README.md"))
            {
                format!("README-only changes since v{prev}")
            } else if is_docs_rs_only_diff(&git_output(root, &["diff", "-U0", &range, "--", dir])?)
            {
                format!("docs.rs link updates only since v{prev}")
            } else {
                format!("git changes since v{prev} without changelog fragment")
            };
            notes.push(reason);
        }
        if !notes.is_empty() {
            writeln!(
                draft,
                "# {} = \"{}\" # {}",
                pkg.name,
                bump_version(&pkg.version, ChangeImpact::Patch),
                notes.join("; ")
            )
            .unwrap();
        }
    }
    if let Some(path) = output {
        fs::write(path, draft).map_err(|e| format!("{}: {e}", path.display()))?;
        return Ok(format!("Wrote release plan to {}.\n", path.display()));
    }
    Ok(draft)
}

fn read_text(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn manifest_edit(
    path: &Path,
    package: Option<&str>,
    bumps: &Bumps,
) -> Result<Option<(PathBuf, String)>, String> {
    let original = read_text(path)?;
    let parse = |text: &str| {
        toml::from_str::<toml::Value>(text).map_err(|e| format!("{}: {e}", path.display()))
    };
    let manifest = parse(&original)?;
    let deps = manifest
        .get("workspace")
        .and_then(|w| w.get("dependencies"));
    let section = if package.is_some() {
        "[package]"
    } else {
        "[workspace.dependencies]"
    };
    let mut pending: BTreeSet<_> = bumps
        .keys()
        .filter(|name| match package {
            Some(pkg) => name.as_str() == pkg,
            None => deps.is_some_and(|d| d.get(name.as_str()).is_some()),
        })
        .map(String::as_str)
        .collect();
    let mut updated = String::with_capacity(original.len());
    let mut in_section = false;
    for line in original.split_inclusive('\n') {
        let code = line.split('#').next().unwrap().trim();
        if code.starts_with('[') {
            in_section = code == section;
        }
        if in_section && let Some((key, _)) = code.split_once('=') {
            let name = match package {
                Some(pkg) if key.trim() == "version" => Some(pkg),
                Some(_) => None,
                None => Some(key.trim()),
            };
            if let Some(name) = name
                && pending.remove(name)
            {
                let (old, new) = &bumps[name];
                let expected = format!("version = \"{old}\"");
                if !code.contains(&expected) {
                    return Err(format!(
                        "{}: expected {expected} for {name}",
                        path.display()
                    ));
                }
                updated.push_str(&line.replacen(&expected, &format!("version = \"{new}\""), 1));
                continue;
            }
        }
        updated.push_str(line);
    }
    if !pending.is_empty() {
        return Err(format!(
            "{}: missing version entries for {}",
            path.display(),
            pending.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }
    let result = parse(&updated)?;
    for (name, (_, new)) in bumps {
        let value = match package {
            Some(pkg) if pkg == name => result.get("package").and_then(|p| p.get("version")),
            None if deps.is_some_and(|d| d.get(name.as_str()).is_some()) => {
                result["workspace"]["dependencies"][name.as_str()].get("version")
            }
            _ => continue,
        };
        if value.and_then(toml::Value::as_str) != Some(new.to_string().as_str()) {
            return Err(format!(
                "{}: failed to update version for {name}",
                path.display()
            ));
        }
    }
    Ok((updated != original).then(|| (path.to_owned(), updated)))
}

fn collect_sources(dir: &Path, files: &mut BTreeSet<PathBuf>) -> Result<(), String> {
    for entry in fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if kind.is_dir() {
            collect_sources(&path, files)?;
        } else if kind.is_file() && path.extension().is_some_and(|ext| ext == "rs") {
            files.insert(path);
        }
    }
    Ok(())
}

fn prepare(
    root: &Path,
    ordered: &[PackageInfo],
    dirs: &[PathBuf],
    tags: &BTreeSet<String>,
    path: &Path,
) -> Result<String, String> {
    let plan = ReleasePlan::read(path)?;
    let date = plan
        .date
        .as_deref()
        .map(changelog::parse_date)
        .transpose()?;
    if plan.crates.is_empty() {
        return Err("release plan specifies no crates".into());
    }
    let mut bumps = BTreeMap::new();
    let mut summary = match date {
        Some(d) => format!("Prepared release ({d}):\n"),
        None => "Prepared staged release:\n".to_owned(),
    };
    for (name, ver) in &plan.crates {
        let pkg = ordered
            .iter()
            .find(|p| &p.name == name)
            .ok_or_else(|| format!("unknown publishable crate {name}"))?;
        let tag = format!("{name}-v{ver}");
        if tags.contains(&tag) {
            return Err(format!("git tag {tag} already exists"));
        }
        let released = latest_crate_tag(tags, name).is_some();
        if !ver.pre.is_empty()
            || !ver.build.is_empty()
            || ver < &pkg.version
            || (released && ver == &pkg.version)
        {
            let minimum = if released { "greater than" } else { "at least" };
            return Err(format!(
                "{name}: expected a stable version {minimum} {}, found {ver}",
                pkg.version
            ));
        }
        if ver != &pkg.version {
            bumps.insert(name.clone(), (pkg.version.clone(), ver.clone()));
        }
        writeln!(summary, "  {name}: {} -> {ver}", pkg.version).unwrap();
    }
    let mut edits = Vec::new();
    for pkg in ordered {
        if bumps.contains_key(&pkg.name) {
            edits.extend(manifest_edit(&pkg.manifest_path, Some(&pkg.name), &bumps)?);
        }
    }
    edits.extend(manifest_edit(&root.join("Cargo.toml"), None, &bumps)?);
    let mut files = BTreeSet::from([root.join("README.md")]);
    for dir in dirs {
        let readme = dir.join("README.md");
        if readme.try_exists().map_err(|e| e.to_string())? {
            files.insert(readme);
        }
        let src = dir.join("src");
        if src.try_exists().map_err(|e| e.to_string())? {
            collect_sources(&src, &mut files)?;
        }
    }
    let links: Vec<_> = bumps
        .iter()
        .map(|(name, (old, new))| {
            (
                format!("https://docs.rs/{name}/{old}/"),
                format!("https://docs.rs/{name}/{new}/"),
            )
        })
        .collect();
    for path in files {
        let original = read_text(&path)?;
        let mut updated = original.clone();
        for (old, new) in &links {
            if updated.contains(old) {
                updated = updated.replace(old, new);
            }
        }
        if updated != original {
            edits.push((path, updated));
        }
    }

    changelog::settle_release(root, &plan.crates, date)?;
    for (path, updated) in edits {
        fs::write(&path, updated).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    run_checked(
        Command::new("cargo")
            .current_dir(root)
            .args(["update", "--workspace"]),
    )?;
    Ok(summary)
}

fn run_checked(cmd: &mut Command) -> Result<(), String> {
    let status = cmd.status().map_err(|e| format!("{cmd:?}: {e}"))?;
    if !status.success() {
        return Err(format!("{cmd:?} failed with {status}"));
    }
    Ok(())
}

#[derive(Debug, Default, PartialEq, Eq)]
struct RemoteTag {
    object: String,
    commit: String,
    is_annotated: bool,
}

fn parse_remote_tags(stdout: &str) -> BTreeMap<String, RemoteTag> {
    let mut tags = BTreeMap::<String, RemoteTag>::new();
    for line in stdout.lines() {
        let mut fields = line.split_whitespace();
        let (Some(sha), Some(reference)) = (fields.next(), fields.next()) else {
            continue;
        };
        if let Some(tag) = reference.strip_prefix("refs/tags/") {
            if let Some(name) = tag.strip_suffix("^{}") {
                let remote = tags.entry(name.to_owned()).or_default();
                remote.commit = sha.to_owned();
                remote.is_annotated = true;
            } else {
                let remote = tags.entry(tag.to_owned()).or_default();
                remote.object = sha.to_owned();
                if !remote.is_annotated {
                    remote.commit = sha.to_owned();
                }
            }
        }
    }
    tags
}

#[derive(Debug, PartialEq, Eq)]
enum PublishAction {
    Publish,
    Skip,
}
#[derive(Debug, PartialEq, Eq)]
enum LocalTagAction {
    Create,
    Fetch,
    Verified,
}
#[derive(Debug, PartialEq, Eq)]
enum RemoteTagAction {
    Push,
    Synced,
}

#[derive(Debug, PartialEq, Eq)]
struct ReconcileActions {
    registry: PublishAction,
    local: LocalTagAction,
    remote: RemoteTagAction,
}

fn reconcile_actions(
    tag: &str,
    head: &str,
    published: bool,
    local_tag: Option<(&str, &str)>,
    remote_tag: Option<&RemoteTag>,
    verify_local: impl FnOnce() -> Result<(), String>,
) -> Result<ReconcileActions, String> {
    let remote = if let Some(tag_info) = remote_tag {
        if tag_info.commit != head {
            return Err(format!(
                "remote tag {tag} on origin points to {}, expected {head}",
                tag_info.commit
            ));
        }
        if !tag_info.is_annotated {
            return Err(format!("remote tag {tag} on origin is lightweight"));
        }
        RemoteTagAction::Synced
    } else {
        RemoteTagAction::Push
    };
    let local = if let Some((object, actual)) = local_tag {
        if actual != head {
            return Err(format!(
                "local tag {tag} points to {actual}, expected {head}"
            ));
        }
        verify_local()?;
        if remote_tag.is_some_and(|r| r.object != object) {
            return Err(format!(
                "local tag {tag} and origin have different tag objects"
            ));
        }
        LocalTagAction::Verified
    } else if remote_tag.is_some() {
        LocalTagAction::Fetch
    } else {
        LocalTagAction::Create
    };
    Ok(ReconcileActions {
        registry: if published {
            PublishAction::Skip
        } else {
            PublishAction::Publish
        },
        local,
        remote,
    })
}

fn publish(
    root: &Path,
    ordered: &[PackageInfo],
    dry_run: bool,
    plan: Option<&Path>,
) -> Result<String, String> {
    if !dry_run {
        ensure_clean_worktree(root)?;
    }
    let plan = plan.map(ReleasePlan::read).transpose()?;
    if let Some(plan) = &plan {
        if plan.crates.is_empty() {
            return Err("release plan specifies no crates".into());
        }
        for (name, version) in &plan.crates {
            let pkg = ordered
                .iter()
                .find(|p| &p.name == name)
                .ok_or_else(|| format!("unknown publishable crate {name}"))?;
            if &pkg.version != version {
                return Err(format!(
                    "{name}: planned {version}, working tree has {}",
                    pkg.version
                ));
            }
        }
    }
    let remote = parse_remote_tags(&git_output(root, &["ls-remote", "--tags", "origin"])?);
    let local_tag_oids: BTreeMap<String, String> = git_output(
        root,
        &[
            "for-each-ref",
            "--format=%(refname:short) %(objectname)",
            "refs/tags",
        ],
    )?
    .lines()
    .filter_map(|line| line.split_once(' '))
    .map(|(tag, object)| (tag.to_owned(), object.to_owned()))
    .collect();
    let targets: Vec<_> = if let Some(plan) = plan {
        ordered
            .iter()
            .filter(|p| plan.crates.contains_key(&p.name))
            .collect()
    } else {
        ordered
            .iter()
            .filter(|p| {
                let tag = p.tag();
                remote
                    .get(&tag)
                    .is_none_or(|r| local_tag_oids.get(&tag) != Some(&r.object))
            })
            .collect()
    };
    if targets.is_empty() {
        return Ok(
            "Nothing to reconcile: all publishable crates are tagged locally and on origin.\n"
                .into(),
        );
    }
    let head = git_output(root, &["rev-parse", "HEAD"])?;
    let mut items = Vec::new();
    for pkg in targets {
        let tag = pkg.tag();
        let published = is_published_on_crates_io(&pkg.name, &pkg.version)?;
        let local_tag = if let Some(object) = local_tag_oids.get(&tag) {
            let commit = git_output(root, &["rev-list", "-n", "1", &format!("refs/tags/{tag}")])?;
            Some((object.as_str(), commit))
        } else {
            None
        };
        let actions = reconcile_actions(
            &tag,
            &head,
            published,
            local_tag
                .as_ref()
                .map(|(object, commit)| (*object, commit.as_str())),
            remote.get(&tag),
            || git_output(root, &["verify-tag", &format!("refs/tags/{tag}")]).map(|_| ()),
        )?;
        items.push((pkg, actions));
    }
    let nw = items
        .iter()
        .map(|(p, _)| p.name.len())
        .max()
        .unwrap()
        .max(5);
    let vw = items
        .iter()
        .map(|(p, _)| p.version.to_string().len())
        .max()
        .unwrap()
        .max(7);
    println!("Reconcile plan for HEAD {}", &head[..12.min(head.len())]);
    println!(
        "{:>3}  {:nw$}  {:vw$}  {:9}  {:9}  Remote tag",
        "#", "Crate", "Version", "crates.io", "Local tag"
    );
    for (i, (pkg, actions)) in items.iter().enumerate() {
        let registry = match actions.registry {
            PublishAction::Publish => "publish",
            PublishAction::Skip => "skip",
        };
        let local = match actions.local {
            LocalTagAction::Create => "create",
            LocalTagAction::Fetch => "fetch",
            LocalTagAction::Verified => "verified",
        };
        let remote = match actions.remote {
            RemoteTagAction::Push => "push",
            RemoteTagAction::Synced => "synced",
        };
        println!(
            "{:>3}  {:nw$}  {:vw$}  {registry:9}  {local:9}  {remote}",
            i + 1,
            pkg.name,
            pkg.version.to_string()
        );
    }
    let push_tags: Vec<_> = items
        .iter()
        .filter(|(_, a)| a.remote == RemoteTagAction::Push)
        .map(|(p, _)| p.tag())
        .collect();
    if dry_run {
        let mut unpublished_in_batch = BTreeSet::new();
        for (pkg, actions) in items {
            if actions.registry == PublishAction::Skip {
                continue;
            }
            let PackageInfo { name, version, .. } = pkg;
            let mut cmd = Command::new("cargo");
            cmd.current_dir(root)
                .args(["publish", "--registry", "crates-io"]);
            run_checked(
                Command::new("cargo")
                    .current_dir(root)
                    .args([
                        "package",
                        "--list",
                        "--locked",
                        "--allow-dirty",
                        "--package",
                        name,
                    ])
                    .stdout(Stdio::null()),
            )?;
            println!("Verified package manifest for {name}@{version}");
            if pkg.publish_deps.is_disjoint(&unpublished_in_batch) {
                run_checked(cmd.args([
                    "--dry-run",
                    "--locked",
                    "--allow-dirty",
                    "--package",
                    name,
                ]))?;
            } else {
                let deps: Vec<_> = pkg
                    .publish_deps
                    .intersection(&unpublished_in_batch)
                    .map(String::as_str)
                    .collect();
                println!(
                    "Skipping live-registry publish --dry-run for {name}@{version} until upstream dependencies ({}) are published",
                    deps.join(", ")
                );
            }
            unpublished_in_batch.insert(name.clone());
        }
        if push_tags.is_empty() {
            return Ok("Dry run complete. No tags to push.\n".into());
        }
        return Ok(format!(
            "Dry run complete. Would push tags: {}\n",
            push_tags.join(" ")
        ));
    }
    if push_tags.is_empty()
        && items
            .iter()
            .all(|(_, a)| a.registry == PublishAction::Skip && a.local == LocalTagAction::Verified)
    {
        return Ok("Nothing to reconcile: all target crates are published and tagged locally and on origin.\n".into());
    }
    let count = items.len();
    for (pkg, actions) in items {
        let PackageInfo { name, version, .. } = pkg;
        let tag = pkg.tag();
        let reference = format!("refs/tags/{tag}");
        if actions.local == LocalTagAction::Fetch {
            let refspec = format!("{reference}:{reference}");
            git_output(root, &["fetch", "--no-tags", "origin", &refspec])?;
            git_output(root, &["verify-tag", &reference])?;
            if git_output(root, &["rev-parse", &reference])? != remote[&tag].object {
                return Err(format!("remote tag {tag} changed during reconciliation"));
            }
        }
        if actions.registry == PublishAction::Publish {
            run_checked(Command::new("cargo").current_dir(root).args([
                "publish",
                "--registry",
                "crates-io",
                "--locked",
                "--package",
                name,
            ]))?;
        }
        if actions.local == LocalTagAction::Create {
            let msg = format!("chore: Release {name} version {version}");
            git_output(root, &["tag", "--sign", &tag, "--message", &msg, "HEAD"])?;
            git_output(root, &["verify-tag", &reference])?;
        }
    }
    if push_tags.is_empty() {
        return Ok(format!(
            "Reconciled {count} crates. All target tags are already synced.\n"
        ));
    }
    run_checked(
        Command::new("git")
            .current_dir(root)
            .args(["push", "--no-follow-tags", "origin"])
            .args(
                push_tags
                    .iter()
                    .map(|tag| format!("refs/tags/{tag}:refs/tags/{tag}")),
            ),
    )?;
    Ok(format!(
        "Reconciled {count} crates. Pushed tags: {}\n",
        push_tags.join(" ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_tags_preserve_objects_and_peeled_commits_in_either_order() {
        let refs = "object refs/tags/a\ncommit refs/tags/a^{}\nother refs/tags/b^{}\nobject refs/tags/b\nlight refs/tags/c\nbranch refs/heads/main";
        assert_eq!(
            parse_remote_tags(refs),
            [
                ("a", "object", "commit", true),
                ("b", "object", "other", true),
                ("c", "light", "light", false),
            ]
            .map(|(name, object, commit, is_annotated)| {
                (
                    name.into(),
                    RemoteTag {
                        object: object.into(),
                        commit: commit.into(),
                        is_annotated,
                    },
                )
            })
            .into_iter()
            .collect()
        );
    }

    #[test]
    fn release_plan_propagates_breaks_across_public_normal_dependencies() {
        let packages = [
            ("logforth-core", &[][..]),
            ("logforth-logfmt", &[][..]),
            ("logforth-syslog", &[][..]),
            (
                "logforth-layout-logfmt",
                &["logforth-core", "logforth-logfmt"][..],
            ),
            (
                "logforth-append-syslog",
                &["logforth-core", "logforth-syslog"][..],
            ),
            (
                "logforth",
                &[
                    "logforth-core",
                    "logforth-layout-logfmt",
                    "logforth-append-syslog",
                    "logforth-syslog",
                ][..],
            ),
        ];
        let ordered: Vec<_> = packages
            .into_iter()
            .map(|(name, deps)| PackageInfo {
                name: name.into(),
                version: Version::new(0, 5, 2),
                dir: PathBuf::new(),
                manifest_path: PathBuf::new(),
                normal_deps: deps.iter().map(|d| (*d).into()).collect(),
                publish_deps: BTreeSet::new(),
            })
            .collect();
        let tags = ordered.iter().map(PackageInfo::tag).collect();
        let breaking = Version::new(0, 6, 0);
        let patch = Version::new(0, 5, 3);
        for (source, impact, expected) in [
            (
                "logforth-core",
                ChangeImpact::Breaking,
                vec![
                    ("logforth-core", &breaking),
                    ("logforth-layout-logfmt", &breaking),
                    ("logforth-append-syslog", &breaking),
                    ("logforth", &breaking),
                ],
            ),
            (
                "logforth-logfmt",
                ChangeImpact::Breaking,
                vec![
                    ("logforth-logfmt", &breaking),
                    ("logforth-layout-logfmt", &patch),
                ],
            ),
            (
                "logforth-syslog",
                ChangeImpact::Breaking,
                vec![
                    ("logforth-syslog", &breaking),
                    ("logforth-append-syslog", &breaking),
                    ("logforth", &breaking),
                ],
            ),
            (
                "logforth-append-syslog",
                ChangeImpact::Patch,
                vec![("logforth-append-syslog", &patch)],
            ),
        ] {
            let planned =
                compute_release_plan(&ordered, &tags, &BTreeMap::from([(source.into(), impact)]));
            let versions: BTreeMap<_, _> = planned
                .iter()
                .map(|(n, p)| (n.as_str(), &p.version))
                .collect();
            assert_eq!(versions, expected.into_iter().collect(), "{source}");
        }
        let planned = compute_release_plan(
            &ordered,
            &tags,
            &BTreeMap::from([
                ("logforth".into(), ChangeImpact::Patch),
                ("logforth-core".into(), ChangeImpact::Breaking),
                ("logforth-syslog".into(), ChangeImpact::Breaking),
            ]),
        );
        assert_eq!(
            planned["logforth"].reasons,
            [
                "fragment (compatible)",
                "propagated from logforth-core (+3 more)"
            ]
        );
        let new = compute_release_plan(&ordered, &BTreeSet::new(), &BTreeMap::new());
        assert!(
            ordered
                .iter()
                .all(|p| new[&p.name].version == p.version && new[&p.name].impact.is_none())
        );
    }

    #[test]
    fn bump_uses_stable_and_pre_one_semver_rules() {
        let stable = Version::new(2, 4, 8);
        assert_eq!(
            bump_version(&stable, ChangeImpact::Breaking),
            Version::new(3, 0, 0)
        );
        assert_eq!(
            bump_version(&stable, ChangeImpact::Minor),
            Version::new(2, 5, 0)
        );
        assert_eq!(
            bump_version(&stable, ChangeImpact::Patch),
            Version::new(2, 4, 9)
        );
        assert_eq!(
            bump_version(&Version::new(0, 4, 8), ChangeImpact::Minor),
            Version::new(0, 4, 9)
        );
    }

    #[test]
    fn docs_rs_rewrites_must_preserve_each_hunk() {
        let link = "@@ -1 +1 @@\n-/// https://docs.rs/core/0.5.0/ and https://docs.rs/api/1.0.0/\n+/// https://docs.rs/core/0.6.0/ and https://docs.rs/api/1.1.0/";
        assert!(is_docs_rs_only_diff(link));
        assert!(!is_docs_rs_only_diff(&format!("{link} new text")));
        assert!(!is_docs_rs_only_diff(&format!(
            "{link}\n@@ -8 +8 @@\n-fn old()\n+fn new()"
        )));
        assert!(!is_docs_rs_only_diff(
            "@@ -1 +0,0 @@\n-old\n@@ -8,0 +8 @@\n+old"
        ));
        assert!(!is_docs_rs_only_diff("diff --git a/doc b/doc"));
    }

    #[test]
    fn reconciliation_retries_push_and_rejects_conflicting_tags() {
        let local = Some(("object", "head"));
        let remote = RemoteTag {
            object: "object".into(),
            commit: "head".into(),
            is_annotated: true,
        };
        let actions = reconcile_actions("v1", "head", true, local, None, || Ok(())).unwrap();
        assert_eq!(
            actions,
            ReconcileActions {
                registry: PublishAction::Skip,
                local: LocalTagAction::Verified,
                remote: RemoteTagAction::Push
            }
        );
        let missing_local = || panic!("missing local tag");
        let actions =
            reconcile_actions("v1", "head", true, None, Some(&remote), missing_local).unwrap();
        assert_eq!(
            actions,
            ReconcileActions {
                registry: PublishAction::Skip,
                local: LocalTagAction::Fetch,
                remote: RemoteTagAction::Synced,
            }
        );
        assert!(
            reconcile_actions(
                "v1",
                "head",
                true,
                Some(("re-signed", "head")),
                Some(&remote),
                || Ok(())
            )
            .is_err()
        );
        let lightweight = RemoteTag {
            object: "head".into(),
            commit: "head".into(),
            is_annotated: false,
        };
        assert!(
            reconcile_actions("v1", "head", true, None, Some(&lightweight), missing_local).is_err()
        );
        let err = reconcile_actions("v1", "head", true, Some(("object", "old")), None, || {
            panic!("unexpected verification")
        })
        .unwrap_err();
        assert_eq!(err, "local tag v1 points to old, expected head");
        let stale = RemoteTag {
            commit: "old".into(),
            ..remote
        };
        let err =
            reconcile_actions("v1", "head", true, None, Some(&stale), missing_local).unwrap_err();
        assert_eq!(err, "remote tag v1 on origin points to old, expected head");
        assert!(
            reconcile_actions("v1", "head", true, local, None, || Err(
                "invalid signature".into()
            ))
            .is_err()
        );
    }
}
