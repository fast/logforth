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

use clap::Parser;
use clap::Subcommand;
use semver::Version;
use toml_edit::DocumentMut;
use toml_edit::Formatted;
use toml_edit::Item;

use crate::changelog;
use crate::changelog::ChangeImpact;
use crate::changelog::PackageInfo;
use crate::changelog::Workspace;

#[derive(Parser)]
pub struct CommandRelease {
    #[command(subcommand)]
    sub: Option<ReleaseSubcommand>,
}

#[derive(Subcommand)]
enum ReleaseSubcommand {
    /// Show publish order and current release state.
    Status,
    /// Apply CRATE=VERSION bumps: settle staged changelogs, update manifests/docs.rs links, and
    /// refresh Cargo.lock.
    Prepare {
        #[arg(required = true, value_name = "CRATE=VERSION", value_parser = parse_crate_version)]
        crates: Vec<(String, Version)>,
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
        let workspace = Workspace::load(root)?;
        match sub {
            ReleaseSubcommand::Status => status(
                root,
                &workspace,
                &git_tags(root)?,
                &changelog::staged_releases(&workspace, root)?,
            ),
            ReleaseSubcommand::Prepare { crates } => {
                prepare(root, &workspace, &git_tags(root)?, crates)
            }
            ReleaseSubcommand::Publish { dry_run } => {
                let targets = staged_targets(
                    &workspace.ordered,
                    &changelog::staged_releases(&workspace, root)?,
                )?;
                publish(root, &targets, dry_run)
            }
            ReleaseSubcommand::Tag { dry_run } => {
                let targets = staged_targets(
                    &workspace.ordered,
                    &changelog::staged_releases(&workspace, root)?,
                )?;
                tag(root, &targets, dry_run)
            }
            ReleaseSubcommand::Date { date } => {
                let targets = staged_targets(
                    &workspace.ordered,
                    &changelog::staged_releases(&workspace, root)?,
                )?;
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
                let updated = changelog::record_release_date(&workspace, root, date)?;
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
    workspace: &Workspace,
    tags: &BTreeSet<String>,
    staged: &BTreeMap<String, Version>,
) -> Result<String, String> {
    let rows: Vec<_> = workspace
        .ordered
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
        changelog::unreleased_count(workspace, root)?
    )
    .unwrap();
    if staged.is_empty() {
        let suggestion = suggested_release(root, workspace, tags)?;
        if !suggestion.is_empty() {
            writeln!(out, "\nSuggested release:").unwrap();
            out.push_str(&suggestion);
        }
    }
    Ok(out)
}

type Bumps = BTreeMap<String, (Version, Version)>;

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
            breaking_deps.push(dep.as_str());
            let propagated = if is_public_dep(&pkg.name, dep) {
                ChangeImpact::Breaking
            } else {
                ChangeImpact::Patch
            };
            impact = impact.max(Some(propagated));
        }
        if breaking_deps.len() > 3 {
            reasons.push(format!(
                "propagated from {} dependencies",
                breaking_deps.len()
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

fn suggested_release(
    root: &Path,
    workspace: &Workspace,
    tags: &BTreeSet<String>,
) -> Result<String, String> {
    let impacts = changelog::unreleased_impacts(workspace, root)?;
    let planned = compute_release_plan(&workspace.ordered, tags, &impacts);
    let mut draft = String::new();
    let mut specs = Vec::new();
    for (name, item) in &planned {
        let spec = format!("{name}={}", item.version);
        writeln!(draft, "  {spec}  # {}", item.reasons.join(", ")).unwrap();
        specs.push(spec);
    }
    let compatible = planned
        .values()
        .any(|p| matches!(p.impact, Some(ChangeImpact::Patch | ChangeImpact::Minor)));
    for pkg in &workspace.ordered {
        if planned.contains_key(&pkg.name) {
            continue;
        }
        let patch = bump_version(&pkg.version, ChangeImpact::Patch);
        if pkg.name == "logforth" && compatible {
            writeln!(
                draft,
                "  # logforth={patch}  # optional: raise facade dependency floors"
            )
            .unwrap();
        }
        let prev = latest_crate_tag(tags, &pkg.name).expect("unreleased crates are planned");
        let range = format!("{}-v{prev}..HEAD", pkg.name);
        let dir = pkg.dir.to_str().expect("Cargo metadata paths are UTF-8");
        let count = git_output(root, &["rev-list", "--count", &range, "--", dir])?;
        if count != "0" {
            writeln!(
                draft,
                "  # {}={patch}  # {count} commit(s) since v{prev} without changelog fragment",
                pkg.name
            )
            .unwrap();
        }
    }
    if !specs.is_empty() {
        writeln!(draft, "\ncargo x release prepare {}", specs.join(" ")).unwrap();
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
    Ok(edit_manifest(&original, path, package, bumps)?.map(|updated| (path.to_owned(), updated)))
}

fn edit_manifest(
    original: &str,
    path: &Path,
    package: Option<&str>,
    bumps: &Bumps,
) -> Result<Option<String>, String> {
    let mut manifest = original
        .parse::<DocumentMut>()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let mut changed = false;
    for (name, (old, new)) in bumps {
        let version = match package {
            Some(pkg) if pkg != name => continue,
            Some(_) => manifest
                .get_mut("package")
                .and_then(|pkg| pkg.get_mut("version")),
            None => {
                let Some(dep) = manifest
                    .get_mut("workspace")
                    .and_then(|workspace| workspace.get_mut("dependencies"))
                    .and_then(Item::as_table_like_mut)
                    .and_then(|deps| deps.get_mut(name))
                else {
                    continue;
                };
                if dep.is_str() {
                    Some(dep)
                } else {
                    dep.get_mut("version")
                }
            }
        };
        let expected = || format!("{}: expected version \"{old}\" for {name}", path.display());
        let Some(toml_edit::Value::String(value)) = version.and_then(Item::as_value_mut) else {
            return Err(expected());
        };
        if *value.value() != old.to_string() {
            return Err(expected());
        }
        if old != new {
            let mut replacement = Formatted::new(new.to_string());
            *replacement.decor_mut() = value.decor().clone();
            *value = replacement;
            changed = true;
        }
    }
    if !changed {
        return Ok(None);
    }
    let updated = manifest.to_string();
    Ok((updated != original).then_some(updated))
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

fn parse_crate_version(raw: &str) -> Result<(String, Version), String> {
    let (name, version) = raw
        .split_once('=')
        .filter(|(name, _)| !name.is_empty())
        .ok_or_else(|| format!("expected CRATE=VERSION, found {raw:?}"))?;
    let version = Version::parse(version).map_err(|e| format!("{name}: {e}"))?;
    Ok((name.into(), version))
}

fn is_breaking_bump(old: &Version, new: &Version) -> bool {
    (old.major == 0 && new.minor > old.minor) || new.major > old.major
}

fn is_public_dep(dependent: &str, dep: &str) -> bool {
    !(dependent == "logforth-layout-logfmt" && dep == "logforth-logfmt")
}

fn validate_breaking_propagation(
    ordered: &[PackageInfo],
    plan: &BTreeMap<String, Version>,
) -> Result<(), String> {
    let breaking_upstreams: BTreeSet<_> = ordered
        .iter()
        .filter(|pkg| {
            plan.get(&pkg.name)
                .is_some_and(|new| is_breaking_bump(&pkg.version, new))
        })
        .map(|pkg| pkg.name.as_str())
        .collect();
    let mut requires_breaking = BTreeSet::new();
    for pkg in ordered {
        let name = pkg.name.as_str();
        let public_deps = pkg
            .normal_deps
            .iter()
            .filter(|dep| is_public_dep(name, dep));
        if !public_deps.clone().any(|dep| {
            breaking_upstreams.contains(dep.as_str()) || requires_breaking.contains(dep.as_str())
        }) {
            continue;
        }
        requires_breaking.insert(name);
        let Some(new) = plan.get(name) else { continue };
        if !is_breaking_bump(&pkg.version, new) {
            return Err(format!(
                "{name} must receive a breaking bump when shipping with breaking upstream dependency changes"
            ));
        }
        for dep in public_deps {
            if requires_breaking.contains(dep.as_str()) && !plan.contains_key(dep) {
                return Err(format!(
                    "{name} cannot be released alongside breaking upstream changes while its public dependency {dep} is not also bumped"
                ));
            }
        }
    }
    Ok(())
}

fn prepare(
    root: &Path,
    workspace: &Workspace,
    tags: &BTreeSet<String>,
    crates: Vec<(String, Version)>,
) -> Result<String, String> {
    let mut plan = BTreeMap::new();
    for (name, version) in crates {
        if plan.insert(name.clone(), version).is_some() {
            return Err(format!("duplicate crate {name}"));
        }
    }
    let mut bumps = BTreeMap::new();
    let mut summary = "Prepared staged release:\n".to_owned();
    for (name, ver) in &plan {
        let current = workspace
            .versions
            .get(name)
            .ok_or_else(|| format!("unknown publishable crate {name}"))?;
        let tag = format!("{name}-v{ver}");
        if tags.contains(&tag) {
            return Err(format!("git tag {tag} already exists"));
        }
        let latest = latest_crate_tag(tags, name);
        if !ver.pre.is_empty() || !ver.build.is_empty() {
            return Err(format!("{name}: expected a stable version, found {ver}"));
        }
        if ver < current || (latest.is_some() && ver == current) {
            return Err(format!(
                "{name}: invalid target version {ver} for current version {current}"
            ));
        }
        if let Some(prev) = latest
            && ver <= &prev
        {
            return Err(format!(
                "{name}: {ver} must be newer than released version {prev}"
            ));
        }
        if ver != current {
            bumps.insert(name.clone(), (current.clone(), ver.clone()));
        }
        writeln!(summary, "  {name}: {current} -> {ver}").unwrap();
    }
    validate_breaking_propagation(&workspace.ordered, &plan)?;
    let mut edits = Vec::new();
    for pkg in &workspace.ordered {
        if bumps.contains_key(&pkg.name) {
            edits.extend(manifest_edit(&pkg.manifest_path, Some(&pkg.name), &bumps)?);
        }
    }
    edits.extend(manifest_edit(&root.join("Cargo.toml"), None, &bumps)?);
    let mut files = BTreeSet::from([root.join("README.md")]);
    for dir in &workspace.dirs {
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

    changelog::settle_release(workspace, root, &plan)?;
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
        return Err("no staged crate releases in changes/archive.toml".into());
    }
    let mut to_publish = Vec::new();
    for &pkg in targets {
        let PackageInfo { name, version, .. } = pkg;
        if is_published_on_crates_io(name, version)? {
            println!("Skipping {name}@{version} (already on crates.io)");
        } else {
            to_publish.push(pkg);
        }
    }
    if to_publish.is_empty() {
        return Ok("All staged crates are already published on crates.io.\n".into());
    }
    let mut cmd = Command::new("cargo");
    cmd.current_dir(root)
        .args(["publish", "--registry", "crates-io", "--locked"]);
    if dry_run {
        cmd.args(["--dry-run", "--allow-dirty"]);
    }
    let mut names = Vec::new();
    for pkg in to_publish {
        cmd.args(["--package", &pkg.name]);
        names.push(format!("{}@{}", pkg.name, pkg.version));
    }
    run_checked(&mut cmd)?;
    let names = names.join(", ");
    if dry_run {
        Ok(format!("Dry run complete for {names}.\n"))
    } else {
        Ok(format!("Published staged crates: {names}\n"))
    }
}

fn tag(root: &Path, targets: &[&PackageInfo], dry_run: bool) -> Result<String, String> {
    if targets.is_empty() {
        return Err("no staged crate releases in changes/archive.toml".into());
    }
    if !dry_run {
        ensure_clean_worktree(root)?;
    }
    let local_tags = git_tags(root)?;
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
    fn manifest_edits_preserve_formatting_and_check_versions() {
        let path = Path::new("Cargo.toml");
        let bumps = ["foo", "bar", "baz", "absent"]
            .into_iter()
            .map(|name| (name.into(), (Version::new(1, 0, 0), Version::new(2, 0, 0))))
            .collect();
        let package =
            "[package]\nversion  =  \"1.0.0\" # release\n[dependencies]\nfoo = \"1.0.0\"\n";
        assert_eq!(
            edit_manifest(package, path, Some("foo"), &bumps).unwrap(),
            Some(package.replacen("1.0.0", "2.0.0", 1))
        );

        let workspace = |version: &str| {
            format!(
                r#"[workspace.dependencies]
foo = {{ path = "foo",  version = "{version}"  }} # inline
bar = "{version}"  # plain
other = {{ version = "1.0.0" }}

[workspace.dependencies.baz]
version  = "{version}" # subtable
"#
            )
        };
        assert_eq!(
            edit_manifest(&workspace("1.0.0"), path, None, &bumps).unwrap(),
            Some(workspace("2.0.0"))
        );
        assert!(edit_manifest(&workspace("1.1.0"), path, None, &bumps).is_err());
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
        let new = compute_release_plan(&ordered, &BTreeSet::new(), &BTreeMap::new());
        assert!(
            ordered
                .iter()
                .all(|p| new[&p.name].version == p.version && new[&p.name].impact.is_none())
        );
    }

    #[test]
    fn validate_breaking_propagation_rejects_unbumped_public_intermediate() {
        let packages = [
            ("logforth-core", 5, &[][..]),
            ("logforth-logfmt", 1, &[][..]),
            ("logforth-syslog", 1, &[][..]),
            ("logforth-append-syslog", 5, &["logforth-syslog"][..]),
            ("logforth-layout-json", 5, &["logforth-core"][..]),
            ("logforth-layout-logfmt", 5, &["logforth-logfmt"][..]),
            ("logforth", 31, &["logforth-layout-json"][..]),
        ];
        let ordered = packages.map(|(name, minor, deps)| PackageInfo {
            name: name.into(),
            version: Version::new(0, minor, 0),
            manifest_path: PathBuf::new(),
            dir: PathBuf::new(),
            normal_deps: deps.iter().map(|dep| (*dep).into()).collect(),
        });
        let mut plan = BTreeMap::from([
            ("logforth-core".into(), Version::new(0, 6, 0)),
            ("logforth".into(), Version::new(0, 32, 0)),
        ]);
        assert!(validate_breaking_propagation(&ordered, &plan).is_err());
        plan.insert("logforth-layout-json".into(), Version::new(0, 5, 1));
        assert!(validate_breaking_propagation(&ordered, &plan).is_err());
        plan.insert("logforth-layout-json".into(), Version::new(0, 6, 0));
        validate_breaking_propagation(&ordered, &plan).unwrap();

        let standalone = BTreeMap::from([("logforth-syslog".into(), Version::new(0, 2, 0))]);
        validate_breaking_propagation(&ordered, &standalone).unwrap();
        let private = BTreeMap::from([
            ("logforth-logfmt".into(), Version::new(0, 2, 0)),
            ("logforth-layout-logfmt".into(), Version::new(0, 5, 1)),
        ]);
        validate_breaking_propagation(&ordered, &private).unwrap();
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
