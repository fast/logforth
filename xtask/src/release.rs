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
use std::fs;
use std::path::Path;
use std::path::PathBuf;
use std::process;

use clap::Parser;
use clap::Subcommand;
use semver::Version;
use toml_edit::DocumentMut;

use crate::changelog::Category;
use crate::changelog::ReleaseRecord;
use crate::changelog::format_releases_toml;
use crate::changelog::load_and_validate;
use crate::changelog::render_root_changelog;
use crate::workspace::WorkspaceGraph;
use crate::workspace::publish_tier_key;

#[derive(Parser)]
pub(crate) struct CommandRelease {
    #[command(subcommand)]
    sub: ReleaseSubcommand,
}

#[derive(Subcommand)]
enum ReleaseSubcommand {
    #[command(about = "Plan a release or apply explicit crate versions.")]
    Prepare(CommandReleasePrepare),
}

impl CommandRelease {
    pub(crate) fn run(self) {
        let ReleaseSubcommand::Prepare(cmd) = self.sub;
        if let Err(err) = cmd.run(Path::new(env!("CARGO_WORKSPACE_DIR"))) {
            eprintln!("error: {err}");
            process::exit(1);
        }
    }
}

#[derive(Parser)]
struct CommandReleasePrepare {
    #[arg(value_name = "CRATE=VERSION")]
    specs: Vec<String>,
    #[arg(long)]
    apply: bool,
}

impl CommandReleasePrepare {
    fn run(self, root: &Path) -> Result<(), String> {
        if self.apply && self.specs.is_empty() {
            return Err("explicit CRATE=VERSION targets are required with --apply".into());
        }
        let graph = WorkspaceGraph::load(root)?;
        if self.specs.is_empty() {
            return suggest_release(root, &graph);
        }
        let mut specs = Vec::new();
        for spec in self.specs {
            let (name, version) = spec
                .split_once('=')
                .ok_or_else(|| format!("expected CRATE=VERSION, got {spec}"))?;
            specs.push((
                name.to_owned(),
                Version::parse(version).map_err(|e| format!("{spec}: {e}"))?,
            ));
        }
        let report = prepare_release(root, &graph, &specs, self.apply)?;
        if self.apply {
            let status = process::Command::new("cargo")
                .args(["update", "--workspace"])
                .current_dir(root)
                .status()
                .map_err(|e| format!("cargo update --workspace: {e}"))?;
            if !status.success() {
                return Err(format!(
                    "release files applied, cargo update --workspace failed: {status}"
                ));
            }
        }
        println!(
            "{} release with {} consumed and {} retained fragments:",
            if self.apply { "Applied" } else { "Planned" },
            report.consumed.len(),
            report.retained.len()
        );
        for (name, version) in specs {
            println!("  {name} {} -> {version}", graph.packages[&name].version);
        }
        print_order(&report.publish_order);
        Ok(())
    }
}

pub(crate) fn is_breaking_bump(old: &Version, new: &Version) -> bool {
    if old.major == 0 {
        new.major != 0 || new.minor > old.minor
    } else {
        new.major > old.major
    }
}

pub(crate) fn suggest_next_version(old: &Version, breaking: bool) -> Version {
    if !breaking {
        Version::new(old.major, old.minor, old.patch + 1)
    } else if old.major == 0 {
        Version::new(0, old.minor + 1, 0)
    } else {
        Version::new(old.major + 1, 0, 0)
    }
}

fn print_order(order: &[String]) {
    println!("Publish order:");
    for name in order {
        println!("  Tier {}: {name}", publish_tier_key(name).0 + 1);
    }
}

fn suggest_release(root: &Path, graph: &WorkspaceGraph) -> Result<(), String> {
    let names = graph.packages.keys().cloned().collect();
    let data = load_and_validate(root, &names)?;
    if let Some(record) = data.releases.first()
        && record.date.is_none()
    {
        let order = graph.topological_publish_order(&record.crates.keys().cloned().collect())?;
        println!("Pending undated release in changes/releases.toml:");
        for name in &order {
            println!("  {name} {}", record.crates[name]);
        }
        print_order(&order);
        return Ok(());
    }
    let mut bumps = BTreeMap::<String, bool>::new();
    for entry in data.fragments.values().flat_map(|f| &f.change) {
        let affected: Vec<_> = if entry.workspace {
            names.iter().collect()
        } else {
            entry.crates.iter().collect()
        };
        for name in affected {
            *bumps.entry(name.clone()).or_default() |= entry.category == Category::Breaking;
        }
    }
    let mut counts = BTreeMap::new();
    if root.join(".git").exists() {
        for pkg in graph.packages.values() {
            let tag = format!("{}-v{}", pkg.name, pkg.version);
            let exists = process::Command::new("git")
                .current_dir(root)
                .args([
                    "show-ref",
                    "--verify",
                    "--quiet",
                    &format!("refs/tags/{tag}"),
                ])
                .status()
                .map_err(|e| e.to_string())?;
            if !exists.success() {
                if exists.code() == Some(1) {
                    continue;
                }
                return Err(format!("git show-ref failed for {tag}: {exists}"));
            }
            let output = process::Command::new("git")
                .current_dir(root)
                .args([
                    "rev-list",
                    "--count",
                    &format!("{tag}..HEAD"),
                    "--",
                    pkg.rel_dir.as_str(),
                    &format!(":(exclude){}/README.md", pkg.rel_dir),
                ])
                .output()
                .map_err(|e| e.to_string())?;
            if !output.status.success() {
                return Err(String::from_utf8_lossy(&output.stderr).into_owned());
            }
            let count: u64 = String::from_utf8_lossy(&output.stdout)
                .trim()
                .parse()
                .map_err(|e| format!("{tag}: {e}"))?;
            if count > 0 {
                bumps.entry(pkg.name.clone()).or_default();
            }
            counts.insert(&pkg.name, count);
        }
    }

    // Dependencies precede their dependents, so each bump is final when propagated.
    for name in graph.topological_publish_order(&names)? {
        let pkg = &graph.packages[&name];
        if pkg
            .public_deps
            .iter()
            .any(|dep| bumps.get(dep) == Some(&true))
        {
            bumps.insert(name, true);
        } else if pkg.private_deps.iter().any(|dep| bumps.contains_key(dep)) {
            bumps.entry(name).or_default();
        }
    }
    if bumps.is_empty() {
        println!("No release suggested.");
        return Ok(());
    }
    println!(
        "{:<38} {:<12} {:<12} COMMITS",
        "CRATE", "CURRENT", "SUGGESTED"
    );
    let mut specs = Vec::new();
    let order = graph.topological_publish_order(&bumps.keys().cloned().collect())?;
    for name in &order {
        let old = &graph.packages[name].version;
        let new = suggest_next_version(old, bumps[name]);
        let count = counts
            .get(name)
            .map_or_else(|| "-".to_owned(), u64::to_string);
        println!("{name:<38} {old:<12} {new:<12} {count}");
        specs.push(format!("{name}={new}"));
    }
    println!("\ncargo x release prepare {}", specs.join(" "));
    print_order(&order);
    Ok(())
}

pub(crate) struct ReleasePlanReport {
    consumed: Vec<PathBuf>,
    retained: Vec<PathBuf>,
    publish_order: Vec<String>,
}

pub(crate) fn prepare_release(
    root: &Path,
    graph: &WorkspaceGraph,
    specs: &[(String, Version)],
    apply: bool,
) -> Result<ReleasePlanReport, String> {
    if specs.is_empty() {
        return Err("explicit CRATE=VERSION targets are required".into());
    }
    let names = graph.packages.keys().cloned().collect();
    let data = load_and_validate(root, &names)?;
    let mut releases = data.releases;
    if releases.first().is_some_and(|r| r.date.is_none()) {
        return Err("an undated release is already pending in changes/releases.toml; record its release date before preparing another release".into());
    }
    let mut versions = BTreeMap::new();
    let mut breaking = BTreeSet::new();
    let mut initial = BTreeSet::new();
    for (name, version) in specs {
        let pkg = graph
            .packages
            .get(name)
            .ok_or_else(|| format!("unknown crate {name}"))?;
        if version < &pkg.version
            || !version.pre.is_empty()
            || !version.build.is_empty()
            || (version == &pkg.version && has_prior_release(root, name, &releases)?)
        {
            return Err(format!(
                "{name}: expected a stable version greater than {}, got {version}",
                pkg.version
            ));
        }
        if versions.insert(name.clone(), version.to_string()).is_some() {
            return Err(format!("duplicate target {name}"));
        }
        if version == &pkg.version {
            initial.insert(name.clone());
        } else if is_breaking_bump(&pkg.version, version) {
            breaking.insert(name.clone());
        }
    }
    let selected: BTreeSet<_> = versions.keys().cloned().collect();
    let mut consumed = Vec::new();
    let mut retained = Vec::new();
    let mut change = Vec::new();
    for (path, fragment) in data.fragments {
        if fragment.change.iter().any(|e| e.workspace) && selected.len() < graph.packages.len() {
            return Err(format!(
                "{}: workspace-wide fragments require a full-workspace release or splitting into explicit crates",
                path.display()
            ));
        }
        let affected: BTreeSet<_> = fragment
            .change
            .iter()
            .flat_map(|e| e.crates.iter().cloned())
            .collect();
        if affected.is_subset(&selected) {
            change.extend(fragment.change);
            consumed.push(path);
        } else if affected.is_disjoint(&selected) {
            retained.push(path);
        } else {
            let missing: Vec<_> = affected.difference(&selected).cloned().collect();
            return Err(format!(
                "{}: fragment also requires {}",
                path.display(),
                missing.join(", ")
            ));
        }
    }
    let needs_breaking_bump = |name: &String| !breaking.contains(name) && !initial.contains(name);
    for entry in &change {
        if entry.category == Category::Breaking {
            let missing = if entry.workspace {
                names.iter().find(|n| needs_breaking_bump(n))
            } else {
                entry.crates.iter().find(|n| needs_breaking_bump(n))
            };
            if let Some(name) = missing {
                return Err(format!(
                    "breaking change requires a breaking bump for {name}"
                ));
            }
        }
    }
    for pkg in graph.packages.values() {
        if needs_breaking_bump(&pkg.name)
            && let Some(dep) = pkg.public_deps.iter().find(|d| breaking.contains(*d))
        {
            return Err(format!(
                "breaking bump for public dependency {dep} requires a breaking bump for {}",
                pkg.name
            ));
        }
        if !selected.contains(&pkg.name)
            && let Some(dep) = pkg.private_deps.iter().find(|d| breaking.contains(*d))
        {
            return Err(format!(
                "breaking bump for private dependency {dep} requires releasing {}",
                pkg.name
            ));
        }
    }
    for (name, version) in specs {
        if let Some(previous) = releases.iter().find_map(|r| r.crates.get(name))
            && &Version::parse(previous).expect("validated release version") >= version
        {
            return Err(format!(
                "{name} {version} must follow ledger version {previous}"
            ));
        }
    }
    let publish_order = graph.topological_publish_order(&selected)?;
    let mut updates = documentation_updates(root, graph, specs)?;
    if apply {
        let path = root.join("Cargo.toml");
        let mut workspace = read_manifest(&path)?;
        for (name, version) in &versions {
            let manifest_path = &graph.packages[name].manifest_path;
            let mut manifest = read_manifest(manifest_path)?;
            set_version(&mut manifest["package"]["version"], version)?;
            set_version(
                &mut workspace["workspace"]["dependencies"][name]["version"],
                version,
            )?;
            updates.insert(manifest_path.clone(), manifest.to_string());
        }
        updates.insert(path, workspace.to_string());
        releases.insert(
            0,
            ReleaseRecord {
                date: None,
                crates: versions,
                change,
            },
        );
        updates.insert(
            root.join("changes/releases.toml"),
            format_releases_toml(&releases),
        );
        updates.insert(root.join("CHANGELOG.md"), render_root_changelog(&releases));
        for (path, contents) in updates {
            fs::write(&path, contents).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        for path in &consumed {
            fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    Ok(ReleasePlanReport {
        consumed,
        retained,
        publish_order,
    })
}

fn has_prior_release(root: &Path, name: &str, releases: &[ReleaseRecord]) -> Result<bool, String> {
    if releases.iter().any(|r| r.crates.contains_key(name)) {
        return Ok(true);
    }
    if !root.join(".git").exists() {
        return Ok(false);
    }
    let output = process::Command::new("git")
        .current_dir(root)
        .args(["tag", "--list", &format!("{name}-v*")])
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    Ok(!output.stdout.trim_ascii().is_empty())
}

fn read_manifest(path: &Path) -> Result<DocumentMut, String> {
    fs::read_to_string(path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .parse()
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn set_version(item: &mut toml_edit::Item, version: &str) -> Result<(), String> {
    let value = item
        .as_value_mut()
        .filter(|v| v.is_str())
        .ok_or("expected a manifest version string")?;
    let decor = value.decor().clone();
    *value = version.into();
    *value.decor_mut() = decor;
    Ok(())
}

fn documentation_updates(
    root: &Path,
    graph: &WorkspaceGraph,
    specs: &[(String, Version)],
) -> Result<BTreeMap<PathBuf, String>, String> {
    let mut paths = Vec::new();
    if root.join(".git").exists() {
        let output = process::Command::new("git")
            .current_dir(root)
            .args(["ls-files", "-z", "--", "*.md", "*.rs"])
            .output()
            .map_err(|e| e.to_string())?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned());
        }
        let files = std::str::from_utf8(&output.stdout).map_err(|e| e.to_string())?;
        paths.extend(files.split_terminator('\0').map(PathBuf::from));
    } else {
        let mut dirs = vec![PathBuf::new()];
        while let Some(dir) = dirs.pop() {
            for item in fs::read_dir(root.join(&dir)).map_err(|e| e.to_string())? {
                let item = item.map_err(|e| e.to_string())?;
                let path = dir.join(item.file_name());
                let ty = item.file_type().map_err(|e| e.to_string())?;
                if ty.is_dir() && !excluded(&path) {
                    dirs.push(path);
                } else if ty.is_file() {
                    paths.push(path);
                }
            }
        }
    }
    let links: Vec<_> = specs
        .iter()
        .map(|(name, new)| {
            let old = &graph.packages[name].version;
            (
                format!("https://docs.rs/{name}/{old}/"),
                format!("https://docs.rs/{name}/{new}/"),
            )
        })
        .collect();
    let mut updates = BTreeMap::new();
    for path in paths {
        if excluded(&path)
            || !matches!(path.extension().and_then(|s| s.to_str()), Some("md" | "rs"))
        {
            continue;
        }
        let full = root.join(&path);
        if full.is_symlink() {
            continue;
        }
        let contents = fs::read_to_string(&full).map_err(|e| format!("{}: {e}", full.display()))?;
        let mut updated = contents.clone();
        for (old, new) in &links {
            updated = updated.replace(old, new);
        }
        if path == Path::new("README.md")
            && let Some(msrv) = &graph.rust_version
        {
            let short = msrv.split('.').take(2).collect::<Vec<_>>().join(".");
            for (prefix, suffix, replacement) in [
                ("[![MSRV ", "][msrv-badge]]", short.as_str()),
                (
                    "https://img.shields.io/badge/MSRV-",
                    "-green?logo=rust",
                    short.as_str(),
                ),
                ("minimum supported rustc version is ", ".", msrv.as_str()),
            ] {
                let mut offset = 0;
                while let Some(i) = updated[offset..].find(prefix) {
                    let start = offset + i + prefix.len();
                    let tail = &updated[start..];
                    let len = tail
                        .bytes()
                        .take_while(|c| c.is_ascii_digit() || *c == b'.')
                        .count();
                    let old = tail[..len].trim_end_matches('.');
                    if !old.is_empty() && tail[old.len()..].starts_with(suffix) {
                        updated.replace_range(start..start + old.len(), replacement);
                        offset = start + replacement.len();
                    } else {
                        offset = start;
                    }
                }
            }
        }
        if updated != contents {
            updates.insert(full, updated);
        }
    }
    Ok(updates)
}

fn excluded(path: &Path) -> bool {
    ["target", ".git", "changes"]
        .iter()
        .any(|dir| path.starts_with(dir))
        || path == Path::new("CHANGELOG.md")
        || path == Path::new("CHANGELOG-OLD.md")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::PublishablePackage;

    fn ledger(root: &Path) {
        fs::create_dir_all(root.join("changes/unreleased")).unwrap();
        fs::write(root.join("changes/releases.toml"), "").unwrap();
    }

    #[test]
    fn partial_release_updates_only_selected_inputs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        ledger(root);
        let mut crates = Vec::new();
        let mut dependencies = String::from("[workspace.dependencies]\n");
        for (name, version) in [("logforth", "0.31.0"), ("logforth-core", "0.5.0")] {
            let path = root.join(name);
            fs::create_dir(&path).unwrap();
            let manifest_path = path.join("Cargo.toml");
            fs::write(
                &manifest_path,
                format!("[package]\nversion = \"{version}\" # current\n"),
            )
            .unwrap();
            dependencies.push_str(&format!(
                "{name} = {{ version = \"{version}\", path = \"{name}\" }}\n"
            ));
            crates.push(PublishablePackage {
                name: name.into(),
                version: version.parse().unwrap(),
                manifest_path,
                rel_dir: name.into(),
                public_deps: vec![],
                private_deps: vec![],
                publish_order_deps: vec![],
            });
        }
        let graph = WorkspaceGraph::new(crates, Some("1.91.0".into()));
        fs::write(root.join("Cargo.toml"), dependencies).unwrap();
        let fragment = |scope| {
            format!("[[change]]\ncategory = \"fix\"\ntext = \"Handle missing data.\"\n{scope}\n")
        };
        let path = root.join("changes/unreleased/facade.toml");
        let retained = root.join("changes/unreleased/core.toml");
        let keep = root.join("changes/unreleased/.gitkeep");
        fs::write(&keep, "").unwrap();
        let other = fragment("crates = [\"logforth-core\"]");
        fs::write(&retained, &other).unwrap();
        let specs = [("logforth".into(), Version::new(0, 32, 0))];
        for (scope, reason) in [
            (
                "crates = [\"logforth\", \"logforth-core\"]",
                "logforth-core",
            ),
            ("workspace = true", "full-workspace"),
        ] {
            fs::write(&path, fragment(scope)).unwrap();
            let err = prepare_release(root, &graph, &specs, true).err().unwrap();
            assert!(err.contains("facade.toml") && err.contains(reason), "{err}");
        }
        fs::write(&path, fragment("crates = [\"logforth\"]")).unwrap();
        let links = |facade| {
            format!(
                "https://docs.rs/logforth/{facade}/ https://docs.rs/logforth-core/{}/ https://docs.rs/log/{}/",
                "0.5.0", "0.4.31"
            )
        };
        let readme = |version, short, msrv| {
            format!(
                "{}\n[![MSRV {short}][msrv-badge]]\nhttps://img.shields.io/badge/MSRV-{short}-green?logo=rust\nminimum supported rustc version is {msrv}.\n",
                links(version)
            )
        };
        let before = readme("0.31.0", "1.85", "1.85.0");
        fs::write(root.join("README.md"), &before).unwrap();
        fs::write(root.join("CHANGELOG-OLD.md"), &before).unwrap();
        prepare_release(root, &graph, &specs, false).unwrap();
        assert!(path.exists());
        assert_eq!(fs::read_to_string(root.join("README.md")).unwrap(), before);
        prepare_release(root, &graph, &specs, true).unwrap();
        let next = [("logforth-core".into(), Version::new(0, 5, 1))];
        let err = prepare_release(root, &graph, &next, true).err().unwrap();
        assert!(
            err.contains("an undated release is already pending"),
            "{err}"
        );
        assert!(!path.exists() && keep.exists());
        assert_eq!(fs::read_to_string(retained).unwrap(), other);
        assert_eq!(
            fs::read_to_string(root.join("CHANGELOG-OLD.md")).unwrap(),
            before
        );
        assert_eq!(
            fs::read_to_string(root.join("README.md")).unwrap(),
            readme("0.32.0", "1.91", "1.91.0")
        );
        assert_eq!(read_manifest(&root.join("Cargo.toml")).unwrap()["workspace"]["dependencies"]["logforth"]["version"].as_str(), Some("0.32.0"));
        assert!(
            fs::read_to_string(root.join("logforth/Cargo.toml"))
                .unwrap()
                .contains("\"0.32.0\" # current")
        );
        let data = load_and_validate(root, &graph.packages.keys().cloned().collect()).unwrap();
        assert_eq!(data.releases[0].change.len(), 1);
        assert_eq!(
            data.releases[0].crates.keys().collect::<Vec<_>>(),
            ["logforth"]
        );
        assert_eq!(
            fs::read_to_string(root.join("CHANGELOG.md")).unwrap(),
            render_root_changelog(&data.releases)
        );
    }

    #[test]
    fn breaking_changes_follow_runtime_dependencies() {
        let graph = WorkspaceGraph::load(Path::new(env!("CARGO_WORKSPACE_DIR"))).unwrap();
        let dir = tempfile::tempdir().unwrap();
        ledger(dir.path());
        let prepare = |targets: &[(&str, bool)]| {
            let specs: Vec<_> = targets
                .iter()
                .map(|&(n, breaking)| {
                    (
                        n.to_owned(),
                        suggest_next_version(&graph.packages[n].version, breaking),
                    )
                })
                .collect();
            prepare_release(dir.path(), &graph, &specs, false)
        };
        for (name, dependent) in [
            ("logforth-core", "logforth"),
            ("logforth-syslog", "logforth-append-syslog"),
            ("logforth-logfmt", "logforth-layout-logfmt"),
        ] {
            let err = prepare(&[(name, true)]).err().unwrap();
            assert!(err.contains(name) && err.contains(dependent), "{err}");
        }
        let peripheral = "logforth-append-opentelemetry";
        assert!(prepare(&[(peripheral, true), ("logforth", false)]).is_err());
        prepare(&[(peripheral, true), ("logforth", true)]).unwrap();
        prepare(&[("logforth-logfmt", true), ("logforth-layout-logfmt", false)]).unwrap();
        fs::write(dir.path().join("changes/unreleased/incompatible.toml"), "[[change]]\ncategory = 'breaking'\ncrates = ['logforth']\ntext = 'Remove an obsolete API.'\n").unwrap();
        assert!(prepare(&[("logforth", false)]).is_err());
    }

    #[test]
    fn initial_release_can_keep_the_manifest_version() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        ledger(root);
        let name = "example";
        let version = Version::new(0, 1, 0);
        let graph = WorkspaceGraph::new(
            vec![PublishablePackage {
                name: name.into(),
                version: version.clone(),
                manifest_path: root.join("example/Cargo.toml"),
                rel_dir: name.into(),
                public_deps: vec![],
                private_deps: vec![],
                publish_order_deps: vec![],
            }],
            None,
        );
        let specs = [(name.into(), version)];
        fs::write(root.join("changes/unreleased/example.toml"), "[[change]]\ncategory = 'breaking'\ncrates = ['example']\ntext = 'Replace the draft API.'").unwrap();
        prepare_release(root, &graph, &specs, false).unwrap();
        fs::write(
            root.join("changes/releases.toml"),
            "[[release]]\ndate = '2026-01-01'\n[release.crates]\nexample = '0.1.0'",
        )
        .unwrap();
        let err = prepare_release(root, &graph, &specs, false).err().unwrap();
        assert!(
            err.contains("expected a stable version greater than 0.1.0"),
            "{err}"
        );
    }

    #[test]
    fn publish_order_honors_versioned_dev_dependencies() {
        let graph = WorkspaceGraph::load(Path::new(env!("CARGO_WORKSPACE_DIR"))).unwrap();
        let order = graph
            .topological_publish_order(&graph.packages.keys().cloned().collect())
            .unwrap();
        let position = |n| order.iter().position(|v| v == n).unwrap();
        for appender in ["logforth-append-file", "logforth-append-opentelemetry"] {
            assert!(position("logforth-layout-json") < position(appender));
        }
        for name in ["logforth-logfmt", "logforth-syslog"] {
            assert!(position(name) < position("logforth-core"));
        }
        for name in &order {
            if publish_tier_key(name).0 == 2 {
                assert!(
                    position("logforth-core") < position(name)
                        && position(name) < position("logforth")
                );
            }
        }
    }
}
