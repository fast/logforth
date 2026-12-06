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

use crate::changelog;

#[derive(Parser)]
pub struct CommandRelease {
    #[command(subcommand)]
    sub: Option<ReleaseSubcommand>,
}

#[derive(Subcommand)]
enum ReleaseSubcommand {
    /// Show publish order and current release state.
    Status,
    /// Bump versions, update docs.rs links, archive changelogs, and refresh Cargo.lock.
    Prepare {
        #[arg(required = true, value_name = "CRATE=VERSION")]
        specs: Vec<String>,
    },
    /// Publish pending release crates to crates.io in dependency order.
    Publish {
        #[arg(long)]
        dry_run: bool,
    },
    /// Create and verify GPG-signed release tags on HEAD.
    Tag {
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        push: bool,
    },
    /// Record the UTC release date (YYYY-MM-DD) in changes/archive.toml.
    Date {
        #[arg(value_name = "YYYY-MM-DD")]
        date: String,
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
        let undated = changelog::undated_releases(root)?;
        validate_release_state(&ordered, &tags, &undated)?;
        let batch: Vec<_> = ordered
            .iter()
            .filter(|p| undated.contains_key(&p.name))
            .collect();
        match sub {
            ReleaseSubcommand::Status => status(root, &ordered, &tags, &batch),
            ReleaseSubcommand::Prepare { specs } => {
                if !batch.is_empty() {
                    return Err("an active release batch already has undated entries in changes/archive.toml; finish it before preparing another release".into());
                }
                changelog::check(root)?;
                prepare(root, &ordered, &dirs, &tags, &specs)
            }
            ReleaseSubcommand::Publish { dry_run } => publish(root, &batch, dry_run),
            ReleaseSubcommand::Tag { dry_run, push } => tag(root, &batch, &tags, dry_run, push),
            ReleaseSubcommand::Date { date } => {
                if batch.is_empty() {
                    return Err("no active release batch to record a date for".into());
                }
                for pkg in batch {
                    let tag = pkg.tag();
                    if !tags.contains(&tag) {
                        return Err(format!(
                            "{}@{} is not yet tagged ({tag}); publish and tag the release before recording the release date",
                            pkg.name, pkg.version
                        ));
                    }
                }
                let updated = changelog::set_release_date(root, &date)?;
                let names = updated
                    .iter()
                    .map(|(n, v)| format!("{n} v{v}"))
                    .collect::<Vec<_>>();
                Ok(format!("Recorded {date} for {}.\n", names.join(", ")))
            }
        }
    }
}

struct PackageInfo {
    name: String,
    version: Version,
    manifest_path: PathBuf,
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
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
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

fn validate_release_state(
    ordered: &[PackageInfo],
    tags: &BTreeSet<String>,
    undated: &BTreeMap<String, Version>,
) -> Result<(), String> {
    if tags.is_empty() {
        return Err("no git tags found; run `git fetch --tags`".into());
    }
    for (name, ver) in undated {
        let pkg = ordered.iter().find(|p| &p.name == name).ok_or_else(|| {
            format!(
                "{name} v{ver} in changes/archive.toml has no publishable package in Cargo.toml"
            )
        })?;
        if pkg.version != *ver {
            return Err(format!(
                "{name} v{ver} in changes/archive.toml differs from v{} in Cargo.toml",
                pkg.version
            ));
        }
    }
    for pkg in ordered {
        if !tags.contains(&pkg.tag())
            && !undated.contains_key(&pkg.name)
            && latest_crate_tag(tags, &pkg.name).is_some()
        {
            let PackageInfo { name, version, .. } = pkg;
            return Err(format!(
                "{name} v{version} has no git tag {name}-v{version} and no undated entry in changes/archive.toml (run `git fetch --tags` or archive the release)"
            ));
        }
    }
    Ok(())
}

fn status(
    root: &Path,
    ordered: &[PackageInfo],
    tags: &BTreeSet<String>,
    batch: &[&PackageInfo],
) -> Result<String, String> {
    let rows: Vec<_> = ordered
        .iter()
        .map(|p| {
            let latest = latest_crate_tag(tags, &p.name);
            let state = if !batch.iter().any(|b| b.name == p.name) {
                if latest.is_none() {
                    "unreleased"
                } else {
                    "released"
                }
            } else if tags.contains(&p.tag()) {
                "tagged (pending release date)"
            } else {
                "staged (pending publish & tag)"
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
    if batch.is_empty() {
        writeln!(
            out,
            "\nNo active release batch. Unreleased fragments: {}.",
            changelog::unreleased_fragment_count(root)?
        )
        .unwrap();
    } else {
        let names: Vec<_> = batch
            .iter()
            .map(|p| format!("{}@{}", p.name, p.version))
            .collect();
        writeln!(
            out,
            "\nActive release batch ({} crates): {}",
            names.len(),
            names.join(", ")
        )
        .unwrap();
    }
    Ok(out)
}

type Bumps = BTreeMap<String, (Version, Version)>;

fn parse_bumps(
    ordered: &[PackageInfo],
    tags: &BTreeSet<String>,
    specs: &[String],
) -> Result<Bumps, String> {
    let mut bumps = BTreeMap::new();
    for spec in specs {
        let (name, raw) = spec
            .split_once('=')
            .ok_or_else(|| format!("expected CRATE=VERSION, found {spec}"))?;
        let pkg = ordered
            .iter()
            .find(|p| p.name == name)
            .ok_or_else(|| format!("unknown publishable crate {name}"))?;
        let version = Version::parse(raw).map_err(|e| format!("{spec}: {e}"))?;
        let released = latest_crate_tag(tags, name).is_some();
        if !version.pre.is_empty()
            || !version.build.is_empty()
            || version < pkg.version
            || (released && version == pkg.version)
        {
            let minimum = if released { "greater than" } else { "at least" };
            return Err(format!(
                "{name}: expected a stable version {minimum} {}, found {version}",
                pkg.version
            ));
        }
        let tag = format!("{name}-v{version}");
        if tags.contains(&tag) {
            return Err(format!("git tag {tag} already exists"));
        }
        if bumps
            .insert(name.to_owned(), (pkg.version.clone(), version))
            .is_some()
        {
            return Err(format!("duplicate crate {name}"));
        }
    }
    for (name, (old, new)) in &bumps {
        if VersionReq::parse(&format!("^{old}")).unwrap().matches(new) {
            continue;
        }
        for pkg in ordered {
            if pkg.normal_deps.contains(name) && !bumps.contains_key(&pkg.name) {
                return Err(format!(
                    "breaking bump {name} {old} -> {new} requires bumping dependent crate {}",
                    pkg.name
                ));
            }
        }
    }
    Ok(bumps)
}

struct FileEdit {
    path: PathBuf,
    original: String,
    updated: String,
}

fn read_text(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn manifest_edit(
    path: &Path,
    package: Option<&str>,
    bumps: &Bumps,
) -> Result<Option<FileEdit>, String> {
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
    Ok((updated != original).then(|| FileEdit {
        path: path.to_owned(),
        original,
        updated,
    }))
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
    specs: &[String],
) -> Result<String, String> {
    let bumps = parse_bumps(ordered, tags, specs)?;
    let mut edits = Vec::new();
    let mut names = Vec::new();
    let mut summary = String::from("Prepared releases:\n");
    for pkg in ordered {
        if let Some((old, new)) = bumps.get(&pkg.name) {
            edits.extend(manifest_edit(&pkg.manifest_path, Some(&pkg.name), &bumps)?);
            names.push(pkg.name.clone());
            writeln!(summary, "  {}: {old} -> {new}", pkg.name).unwrap();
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
            edits.push(FileEdit {
                path,
                original,
                updated,
            });
        }
    }

    let mut written = 0;
    let result = edits
        .iter()
        .try_for_each(|edit| {
            written += 1;
            fs::write(&edit.path, &edit.updated)
                .map_err(|e| format!("{}: {e}", edit.path.display()))
        })
        .and_then(|()| changelog::archive_crates(root, &names));
    if let Err(mut err) = result {
        for edit in &edits[..written] {
            if let Err(e) = fs::write(&edit.path, &edit.original) {
                write!(err, "\nfailed to restore {}: {e}", edit.path.display()).unwrap();
            }
        }
        return Err(err);
    }
    run_checked(
        Command::new("cargo")
            .current_dir(root)
            .args(["update", "--workspace"]),
    )?;
    writeln!(
        summary,
        "Updated {} manifest and documentation/source files.",
        edits.len()
    )
    .unwrap();
    Ok(summary)
}

fn run_checked(cmd: &mut Command) -> Result<(), String> {
    let status = cmd.status().map_err(|e| format!("{cmd:?}: {e}"))?;
    if !status.success() {
        return Err(format!("{cmd:?} failed with {status}"));
    }
    Ok(())
}

fn publish(root: &Path, batch: &[&PackageInfo], dry_run: bool) -> Result<String, String> {
    if batch.is_empty() {
        return Err("no active release batch to publish".into());
    }
    if !dry_run {
        ensure_clean_worktree(root)?;
    }
    let mut unpublished_in_batch = BTreeSet::new();
    for pkg in batch {
        let PackageInfo { name, version, .. } = pkg;
        if is_published_on_crates_io(name, version)? {
            println!("Skipping {name}@{version} (already published on crates.io)");
            continue;
        }
        let mut cmd = Command::new("cargo");
        cmd.current_dir(root)
            .arg("publish")
            .args(["--registry", "crates-io"]);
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
                    "Skipping live-registry publish --dry-run for {name}@{version} until upstream batch dependencies ({}) are published",
                    deps.join(", ")
                );
            }
            unpublished_in_batch.insert(name.clone());
        } else {
            run_checked(cmd.args(["--locked", "--package", name]))?;
        }
    }
    if dry_run {
        Ok("Publish dry run complete.\n".into())
    } else {
        Ok("All crates in active release batch are published.\n".into())
    }
}

fn tag(
    root: &Path,
    batch: &[&PackageInfo],
    tags: &BTreeSet<String>,
    dry_run: bool,
    push: bool,
) -> Result<String, String> {
    if batch.is_empty() {
        return Err("no active release batch to tag".into());
    }
    if !dry_run {
        ensure_clean_worktree(root)?;
    }
    let head = git_output(root, &["rev-parse", "HEAD"])?;
    let mut batch_tags = Vec::new();
    for pkg in batch {
        let tag = pkg.tag();
        let msg = format!("chore: Release {} version {}", pkg.name, pkg.version);
        if !dry_run && !is_published_on_crates_io(&pkg.name, &pkg.version)? {
            return Err(format!(
                "{}@{} is not yet published on crates.io; run `cargo x release publish` before tagging",
                pkg.name, pkg.version
            ));
        }
        if tags.contains(&tag) {
            let target = git_output(root, &["rev-parse", &format!("{tag}^{{commit}}")])?;
            if target != head {
                return Err(format!(
                    "tag {tag} already points to another commit ({target}); HEAD is {head}"
                ));
            }
            git_output(root, &["verify-tag", &tag])
                .map_err(|e| format!("existing tag {tag} lacks a valid GPG signature: {e}"))?;
            println!("Verified existing signed tag {tag} on {head}");
        } else if dry_run {
            println!("Would create signed tag {tag} on {head} ({msg:?})");
        } else {
            git_output(root, &["tag", "--sign", &tag, "--message", &msg, "HEAD"])?;
            git_output(root, &["verify-tag", &tag])?;
            println!("Created and verified signed tag {tag}");
        }
        batch_tags.push(tag);
    }
    let names = batch_tags.join(" ");
    if !push {
        return Ok(format!("Push tags when ready: git push origin {names}\n"));
    }
    if dry_run {
        return Ok(format!("Would run: git push origin {names}\n"));
    }
    run_checked(
        Command::new("git")
            .current_dir(root)
            .args(["push", "origin"])
            .args(batch_tags),
    )?;
    Ok(format!("Pushed tags: {names}\n"))
}
