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
    /// Generate an editable release plan TOML.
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
    /// Publish staged crates to crates.io in dependency order.
    Publish {
        #[arg(long)]
        dry_run: bool,
    },
    /// Sign, verify, and push Git tags for staged crates on HEAD.
    Tag {
        #[arg(long)]
        dry_run: bool,
    },
    /// Record the UTC release date once all staged crates have been tagged.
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
        match sub {
            ReleaseSubcommand::Status => status(
                root,
                &ordered,
                &git_tags(root)?,
                &changelog::staged_releases(root)?,
            ),
            ReleaseSubcommand::Prepare { plan } => {
                prepare(root, &ordered, &dirs, &git_tags(root)?, &plan)
            }
            ReleaseSubcommand::Plan { output } => {
                plan(root, &ordered, &git_tags(root)?, output.as_deref())
            }
            ReleaseSubcommand::Publish { dry_run } => {
                let targets = staged_targets(&ordered, &changelog::staged_releases(root)?)?;
                publish(root, &targets, dry_run)
            }
            ReleaseSubcommand::Tag { dry_run } => {
                let targets = staged_targets(&ordered, &changelog::staged_releases(root)?)?;
                tag(root, &targets, &git_tags(root)?, dry_run)
            }
            ReleaseSubcommand::Date { date } => {
                let targets = staged_targets(&ordered, &changelog::staged_releases(root)?)?;
                let tags = git_tags(root)?;
                if targets.iter().any(|pkg| !tags.contains(&pkg.tag())) {
                    return Err(
                        "staged crates have not been tagged yet; run `cargo x release tag` first"
                            .into(),
                    );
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
    let tags: BTreeSet<String> = git_output(root, &["tag", "--list"])?
        .lines()
        .map(str::to_owned)
        .collect();
    if tags.is_empty() {
        return Err("no git tags found; run `git fetch --tags`".into());
    }
    Ok(tags)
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

fn staged_targets<'a>(
    ordered: &'a [PackageInfo],
    staged: &BTreeMap<String, Version>,
) -> Result<Vec<&'a PackageInfo>, String> {
    for (name, version) in staged {
        let pkg = ordered
            .iter()
            .find(|pkg| &pkg.name == name)
            .ok_or_else(|| format!("unknown staged crate {name} in changes/archive.toml"))?;
        if &pkg.version != version {
            return Err(format!(
                "{name}: Cargo.toml has version {}, changes/archive.toml has staged version {version}",
                pkg.version
            ));
        }
    }
    Ok(ordered
        .iter()
        .filter(|pkg| staged.contains_key(&pkg.name))
        .collect())
}

fn status(
    root: &Path,
    ordered: &[PackageInfo],
    tags: &BTreeSet<String>,
    staged: &BTreeMap<String, Version>,
) -> Result<String, String> {
    let rows: Vec<_> = ordered
        .iter()
        .map(|p| {
            let latest = latest_crate_tag(tags, &p.name);
            let tagged = tags.contains(&p.tag());
            let state = match staged.get(&p.name) {
                Some(version) if version != &p.version => "staged (version mismatch)",
                Some(_) if tagged => "staged (tagged)",
                Some(_) => "staged",
                None if tagged => "released",
                None => "untagged",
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
    out.push('\n');
    if !staged.is_empty() {
        let names: Vec<_> = staged
            .iter()
            .map(|(name, version)| format!("{name}@{version}"))
            .collect();
        writeln!(out, "Staged crates ({}): {}", names.len(), names.join(", ")).unwrap();
    }
    writeln!(
        out,
        "Unreleased fragments: {}.",
        changelog::unreleased_count(root)?
    )
    .unwrap();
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
        let count = git_output(root, &["rev-list", "--count", &range, "--", dir])?;
        if count != "0" {
            notes.push(format!(
                "{count} commit(s) since v{prev} without changelog fragment"
            ));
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

fn publish(root: &Path, targets: &[&PackageInfo], dry_run: bool) -> Result<String, String> {
    if targets.is_empty() {
        return Ok(
            "Nothing to publish: no staged crate releases in changes/archive.toml.\n".into(),
        );
    }
    if !dry_run {
        ensure_clean_worktree(root)?;
    }
    let mut unpublished_in_batch = BTreeSet::new();
    let mut published = Vec::new();
    for &pkg in targets {
        let PackageInfo { name, version, .. } = pkg;
        if is_published_on_crates_io(name, version)? {
            println!("Skipping {name}@{version} (already on crates.io)");
            continue;
        }
        let mut cmd = Command::new("cargo");
        cmd.current_dir(root)
            .args(["publish", "--registry", "crates-io"]);
        if dry_run {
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
        } else {
            run_checked(cmd.args(["--locked", "--package", name]))?;
            published.push(format!("{name}@{version}"));
        }
    }
    if dry_run {
        return Ok(format!(
            "Dry run complete for {} staged crate(s).\n",
            targets.len()
        ));
    }
    if published.is_empty() {
        return Ok("Published staged crates: none (all already on crates.io).\n".into());
    }
    Ok(format!(
        "Published staged crates: {}\n",
        published.join(", ")
    ))
}

fn tag(
    root: &Path,
    targets: &[&PackageInfo],
    local_tags: &BTreeSet<String>,
    dry_run: bool,
) -> Result<String, String> {
    if targets.is_empty() {
        return Ok("Nothing to tag: no staged crate releases in changes/archive.toml.\n".into());
    }
    if !dry_run {
        ensure_clean_worktree(root)?;
    }
    let head = git_output(root, &["rev-parse", "HEAD"])?;
    let short = &head[..12.min(head.len())];
    let mut push_tags = Vec::new();
    for pkg in targets {
        let tag = pkg.tag();
        let reference = format!("refs/tags/{tag}");
        if local_tags.contains(&tag) {
            let actual = git_output(root, &["rev-list", "-n", "1", &reference])?;
            if actual != head {
                return Err(format!(
                    "local tag {tag} points to {actual}, expected {head}"
                ));
            }
            git_output(root, &["verify-tag", &reference])?;
            println!("Verified existing signed tag {tag} on {short}");
        } else if dry_run {
            println!("Would create signed tag {tag} on {short}");
        } else {
            let msg = format!("chore: Release {} version {}", pkg.name, pkg.version);
            git_output(root, &["tag", "--sign", &tag, "--message", &msg, "HEAD"])?;
            git_output(root, &["verify-tag", &reference])?;
            println!("Created and verified signed tag {tag} on {short}");
        }
        push_tags.push(tag);
    }
    if dry_run {
        return Ok(format!(
            "Dry run complete. Would push tags: {}\n",
            push_tags.join(" ")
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
    Ok(format!("Tagged and pushed: {}\n", push_tags.join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn staged_targets_preserves_topological_order_and_rejects_version_mismatch() {
        let version = Version::new(1, 0, 0);
        let ordered = ["upstream", "unrelated", "dependent"].map(|name| PackageInfo {
            name: name.into(),
            version: version.clone(),
            manifest_path: PathBuf::new(),
            dir: PathBuf::new(),
            normal_deps: BTreeSet::new(),
            publish_deps: BTreeSet::new(),
        });
        let mut staged = BTreeMap::from([
            ("dependent".into(), version.clone()),
            ("upstream".into(), version.clone()),
        ]);
        let targets = staged_targets(&ordered, &staged).unwrap();
        assert_eq!(
            targets
                .iter()
                .map(|pkg| pkg.name.as_str())
                .collect::<Vec<_>>(),
            ["upstream", "dependent"]
        );

        staged.insert("unknown".into(), version);
        assert!(staged_targets(&ordered, &staged).is_err());
        staged.remove("unknown");
        staged.insert("upstream".into(), Version::new(2, 0, 0));
        assert!(staged_targets(&ordered, &staged).is_err());
    }
}
