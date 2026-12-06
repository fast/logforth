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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UnreleasedChange {
    category: Category,
    #[serde(default)]
    crates: Vec<String>,
    text: String,
    #[serde(default)]
    workspace: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FragmentFile {
    change: Vec<UnreleasedChange>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleaseRecord {
    #[serde(default)]
    date: Option<String>,
    crates: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArchivedChange {
    category: Category,
    text: String,
    crates: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ArchiveFile {
    #[serde(default)]
    release: Vec<ReleaseRecord>,
    #[serde(default)]
    change: Vec<ArchivedChange>,
}

struct ChangelogData {
    fragments: BTreeMap<PathBuf, FragmentFile>,
    archive: ArchiveFile,
}

fn read_toml<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, String> {
    let contents = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    toml::from_str(&contents).map_err(|e| format!("{}: {e}", path.display()))
}

fn validate_text(text: &str) -> Result<(), String> {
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
    Ok(())
}

fn validate_entry(entry: &UnreleasedChange, ws: &Workspace) -> Result<(), String> {
    validate_text(&entry.text)?;
    if entry.workspace != entry.crates.is_empty() {
        return Err("specify either workspace = true or a nonempty crates list".into());
    }
    let mut seen = BTreeSet::new();
    for name in &entry.crates {
        if !ws.contains(name) {
            return Err(format!("unknown crate {name} for this change"));
        }
        if !seen.insert(name) {
            return Err(format!("duplicate crate {name} in change"));
        }
    }
    Ok(())
}

fn valid_date(date: &str) -> bool {
    let b = date.as_bytes();
    if b.len() != 10
        || b[4] != b'-'
        || b[7] != b'-'
        || !b
            .iter()
            .enumerate()
            .all(|(i, c)| matches!(i, 4 | 7) || c.is_ascii_digit())
    {
        return false;
    }
    let year: u32 = date[..4].parse().unwrap();
    let days = match &date[5..7] {
        "01" | "03" | "05" | "07" | "08" | "10" | "12" => 31,
        "04" | "06" | "09" | "11" => 30,
        "02" if year.is_multiple_of(400) || year.is_multiple_of(4) && !year.is_multiple_of(100) => {
            29
        }
        "02" => 28,
        _ => return false,
    };
    year > 0 && (1..=days).contains(&date[8..].parse::<u8>().unwrap())
}

fn load_and_validate(
    root: &Path,
    ws: &Workspace,
    archive_path: &Path,
) -> Result<ChangelogData, String> {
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
        let valid = name
            .to_str()
            .and_then(|s| s.strip_suffix(".toml"))
            .is_some_and(|s| {
                s.split('-').all(|part| {
                    !part.is_empty()
                        && part
                            .bytes()
                            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                })
            });
        if !valid {
            return Err(format!("invalid fragment name: {}", path.display()));
        }
        let fragment: FragmentFile = read_toml(&path)?;
        if fragment.change.is_empty() {
            return Err(format!("empty fragment: {}", path.display()));
        }
        for entry in &fragment.change {
            validate_entry(entry, ws).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        fragments.insert(path, fragment);
    }
    let archive: ArchiveFile = read_toml(archive_path)?;
    archive
        .validate()
        .map_err(|e| format!("{}: {e}", archive_path.display()))?;
    Ok(ChangelogData { fragments, archive })
}

impl ArchiveFile {
    fn validate(&self) -> Result<(), String> {
        let mut newer_date = None;
        let mut newer_versions = BTreeMap::new();
        let mut released_pairs = BTreeSet::new();
        for (i, record) in self.release.iter().enumerate() {
            match record.date.as_deref() {
                None if i > 0 => return Err(format!("release {i} is missing a date")),
                Some(date) if !valid_date(date) => {
                    return Err(format!("release {i}: invalid calendar date {date}"));
                }
                Some(date) if newer_date.is_some_and(|newer| date > newer) => {
                    return Err(format!("release {i}: dates are out of order"));
                }
                date => newer_date = date,
            }
            if record.crates.is_empty() {
                return Err(format!("release {i}: empty crate list"));
            }
            for (name, version) in &record.crates {
                let v = Version::parse(version).map_err(|e| format!("{name} {version}: {e}"))?;
                if !v.pre.is_empty()
                    || !v.build.is_empty()
                    || newer_versions.get(name).is_some_and(|n| n <= &v)
                {
                    return Err(format!(
                        "release {i}: expected strictly descending stable versions for {name}, found {v}"
                    ));
                }
                newer_versions.insert(name, v);
                released_pairs.insert((name, version));
            }
        }
        for entry in &self.change {
            validate_text(&entry.text)?;
            if entry.crates.is_empty() {
                return Err("archived change has no crates".into());
            }
            for pair in &entry.crates {
                if !released_pairs.contains(&pair) {
                    return Err(format!("no release for {} {}", pair.0, pair.1));
                }
            }
        }
        Ok(())
    }
}

fn quoted(value: &str) -> String {
    toml::Value::String(value.to_owned()).to_string()
}

fn format_archive_toml(archive: &ArchiveFile) -> String {
    let mut out = ARCHIVE_HEADER.to_owned();
    for release in &archive.release {
        out.push_str("\n[[release]]\n");
        if let Some(date) = &release.date {
            writeln!(out, "date = {}", quoted(date)).unwrap();
        }
        out.push_str("\n[release.crates]\n");
        out.push_str(&toml::to_string(&release.crates).unwrap());
    }
    for entry in &archive.change {
        out.push_str("\n[[change]]\n");
        writeln!(
            out,
            "category = {}",
            toml::Value::try_from(entry.category).unwrap()
        )
        .unwrap();
        writeln!(out, "text = {}", quoted(&entry.text)).unwrap();
        out.push_str("\n[change.crates]\n");
        out.push_str(&toml::to_string(&entry.crates).unwrap());
    }
    out
}

fn format_fragment_toml(entries: &[UnreleasedChange]) -> String {
    let mut out = String::new();
    for entry in entries {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str("[[change]]\n");
        writeln!(
            out,
            "category = {}",
            toml::Value::try_from(entry.category).unwrap()
        )
        .unwrap();
        if !entry.crates.is_empty() {
            let names: Vec<_> = entry.crates.iter().map(|n| quoted(n)).collect();
            let line = format!("crates = [{}]", names.join(", "));
            if line.chars().count() <= 80 {
                writeln!(out, "{line}").unwrap();
            } else {
                out.push_str("crates = [\n");
                for name in names {
                    writeln!(out, "  {name},").unwrap();
                }
                out.push_str("]\n");
            }
        }
        writeln!(out, "text = {}", quoted(&entry.text)).unwrap();
        if entry.workspace {
            out.push_str("workspace = true\n");
        }
    }
    out
}

impl ChangelogData {
    fn archive(
        mut self,
        archive_path: &Path,
        ws: &Workspace,
        specs: Vec<String>,
        date: Option<String>,
    ) -> Result<(), String> {
        if self
            .archive
            .release
            .first()
            .is_some_and(|r| r.date.is_none())
        {
            return Err("latest release in changes/archive.toml is still missing a release date; run `cargo x changelog release-date YYYY-MM-DD` first".into());
        }
        let mut crates = BTreeMap::new();
        for spec in specs {
            let (name, version) = spec
                .split_once('=')
                .ok_or_else(|| format!("expected CRATE=VERSION, found {spec}"))?;
            if !ws.contains(name) {
                return Err(format!("unknown publishable crate {name}"));
            }
            if crates.insert(name.to_owned(), version.to_owned()).is_some() {
                return Err(format!("duplicate crate {name}"));
            }
        }
        self.archive
            .release
            .insert(0, ReleaseRecord { date, crates });
        self.archive.validate()?;
        let targets = &self.archive.release[0].crates;
        let mut new_changes = Vec::new();
        let mut edits = Vec::new();
        for (path, fragment) in self.fragments {
            let mut pending = Vec::new();
            let mut changed = false;
            for mut entry in fragment.change {
                let names = if entry.workspace {
                    ws.package_names().into_iter().collect()
                } else {
                    std::mem::take(&mut entry.crates)
                };
                let mut matched = BTreeMap::new();
                let mut remaining = Vec::new();
                for name in names {
                    if let Some(version) = targets.get(&name) {
                        matched.insert(name, version.clone());
                    } else {
                        remaining.push(name);
                    }
                }
                if !matched.is_empty() {
                    changed = true;
                    if let Some(previous) = self.archive.change.iter_mut().find(|c| {
                        c.category == entry.category
                            && c.text == entry.text
                            && matched.keys().all(|k| !c.crates.contains_key(k))
                    }) {
                        previous.crates.extend(matched);
                    } else {
                        new_changes.push(ArchivedChange {
                            category: entry.category,
                            text: entry.text.clone(),
                            crates: matched,
                        });
                    }
                }
                if !remaining.is_empty() {
                    remaining.sort_by(|a, b| ws.sort_key(a).cmp(&ws.sort_key(b)));
                    entry.workspace = false;
                    entry.crates = remaining;
                    pending.push(entry);
                }
            }
            if changed {
                edits.push((
                    path,
                    (!pending.is_empty()).then(|| format_fragment_toml(&pending)),
                ));
            }
        }
        new_changes.append(&mut self.archive.change);
        self.archive.change = new_changes;
        fs::write(archive_path, format_archive_toml(&self.archive))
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
}

impl ArchiveFile {
    fn release_date(mut self, archive_path: &Path, date: String) -> Result<(), String> {
        let release = self.release.first_mut().ok_or("archive has no releases")?;
        if release.date.is_some() {
            return Err("latest release already has a date".into());
        }
        release.date = Some(date);
        self.validate()?;
        fs::write(archive_path, format_archive_toml(&self))
            .map_err(|e| format!("{}: {e}", archive_path.display()))
    }
}

fn render_entries<'a>(
    out: &mut String,
    ws: &Workspace,
    mut entries: Vec<(Category, &'a str, Vec<&'a str>)>,
) {
    entries.sort_by_key(|(category, _, names)| {
        (*category, names.iter().map(|n| ws.sort_key(n)).min())
    });
    let mut heading = None;
    for (category, text, mut names) in entries {
        if heading != Some(category) {
            writeln!(out, "\n### {}\n", category.heading()).unwrap();
            heading = Some(category);
        }
        if names.is_empty() {
            writeln!(out, "* {text}").unwrap();
        } else {
            names.sort_by_key(|n| ws.sort_key(n));
            let labels = names
                .into_iter()
                .map(short_crate_label)
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(out, "* **{labels}**: {text}").unwrap();
        }
    }
}

impl ChangelogData {
    fn pending(&self) -> impl Iterator<Item = &UnreleasedChange> {
        self.fragments
            .values()
            .flat_map(|fragment| &fragment.change)
    }

    fn render_unreleased(&self, out: &mut String, ws: &Workspace) {
        if self.fragments.is_empty() {
            out.push_str("\nNo unreleased changes.\n");
            return;
        }
        if self.pending().any(|e| e.workspace) {
            out.push_str("\nAffected crates: all workspace crates.\n");
        } else {
            let mut names: Vec<_> = self.pending().flat_map(|e| &e.crates).collect();
            names.sort_by_key(|n| ws.sort_key(n));
            names.dedup();
            let list = names
                .iter()
                .map(|n| format!("`{n}`"))
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(out, "\nAffected crates: {list}.").unwrap();
        }
        render_entries(
            out,
            ws,
            self.pending()
                .map(|e| {
                    (
                        e.category,
                        e.text.as_str(),
                        e.crates.iter().map(String::as_str).collect(),
                    )
                })
                .collect(),
        );
    }

    fn log(&self, ws: &Workspace, limit: Option<usize>) -> String {
        let mut out = String::from("# Changelog\n");
        if !self.fragments.is_empty() {
            out.push_str("\n## Unreleased\n");
            self.render_unreleased(&mut out, ws);
        }
        let count = ws.package_names().len();
        for release in self
            .archive
            .release
            .iter()
            .take(limit.unwrap_or(usize::MAX))
        {
            writeln!(
                out,
                "\n## {}\n",
                release.date.as_deref().unwrap_or("Pending release")
            )
            .unwrap();
            let mut crates: Vec<_> = release.crates.iter().collect();
            crates.sort_by_key(|(n, _)| ws.sort_key(n));
            let list = crates
                .iter()
                .map(|(n, v)| format!("`{n} v{v}`"))
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(out, "Released crates: {list}.").unwrap();
            let mut entries = Vec::new();
            for change in &self.archive.change {
                let mut matched: Vec<_> = change
                    .crates
                    .iter()
                    .filter(|(n, v)| release.crates.get(*n) == Some(*v))
                    .map(|(n, _)| n.as_str())
                    .collect();
                if !matched.is_empty() {
                    if matched.len() == count && release.crates.len() == count {
                        matched.clear();
                    }
                    entries.push((change.category, change.text.as_str(), matched));
                }
            }
            render_entries(&mut out, ws, entries);
        }
        out.push_str(FOOTER);
        out
    }

    fn crate_history(
        &self,
        ws: &Workspace,
        name: &str,
        from: Option<&Version>,
        to: Option<&Version>,
    ) -> Result<String, String> {
        if !ws.contains(name)
            && !self
                .archive
                .release
                .iter()
                .any(|r| r.crates.contains_key(name))
        {
            return Err(format!("unknown publishable crate {name}"));
        }
        if let (Some(f), Some(t)) = (from, to)
            && f >= t
        {
            return Err(format!("expected --from ({f}) to be less than --to ({t})"));
        }
        let mut out = format!("# Changelog ({name})\n");
        if to.is_none() {
            let entries: Vec<_> = self
                .pending()
                .filter(|e| e.workspace || e.crates.iter().any(|c| c == name))
                .map(|e| (e.category, e.text.as_str(), Vec::new()))
                .collect();
            if !entries.is_empty() {
                out.push_str("\n## Unreleased\n");
                render_entries(&mut out, ws, entries);
            }
        }
        for release in &self.archive.release {
            let Some(version) = release.crates.get(name) else {
                continue;
            };
            let v = Version::parse(version).map_err(|e| e.to_string())?;
            if from.is_some_and(|f| &v <= f) || to.is_some_and(|t| &v > t) {
                continue;
            }
            writeln!(
                out,
                "\n## v{version} ({})",
                release.date.as_deref().unwrap_or("pending")
            )
            .unwrap();
            let entries: Vec<_> = self
                .archive
                .change
                .iter()
                .filter(|e| e.crates.get(name) == Some(version))
                .map(|e| (e.category, e.text.as_str(), Vec::new()))
                .collect();
            if entries.is_empty() {
                out.push_str("\nNo direct changes recorded for this crate.\n");
            } else {
                render_entries(&mut out, ws, entries);
            }
        }
        out.push_str(FOOTER);
        Ok(out)
    }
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
    /// Browse pending changes and archived releases.
    Log {
        #[arg(long, value_name = "N")]
        limit: Option<usize>,
    },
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
        #[arg(long, value_name = "YYYY-MM-DD")]
        date: Option<String>,
    },
    /// Date the newest pending release.
    ReleaseDate {
        #[arg(value_name = "YYYY-MM-DD")]
        date: String,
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
        let data = load_and_validate(root, ws, &archive_path)?;
        match sub {
            ChangelogSubcommand::Unreleased => {
                let mut out = String::from("# Unreleased\n");
                data.render_unreleased(&mut out, ws);
                Ok(out)
            }
            ChangelogSubcommand::Log { limit } => Ok(data.log(ws, limit)),
            ChangelogSubcommand::Crate { name, from, to } => {
                data.crate_history(ws, &name, from.as_ref(), to.as_ref())
            }
            ChangelogSubcommand::Check => Ok(String::new()),
            ChangelogSubcommand::Archive { specs, date } => {
                data.archive(&archive_path, ws, specs, date)?;
                Ok(String::new())
            }
            ChangelogSubcommand::ReleaseDate { date } => {
                data.archive.release_date(&archive_path, date)?;
                Ok(String::new())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_settles_partial_releases_and_preserves_their_history() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dir = root.join("changes/unreleased");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(".gitkeep"), "").unwrap();
        fs::write(root.join("changes/archive.toml"), ARCHIVE_HEADER).unwrap();
        let unrelated = "# Preserve this comment.\n[[change]]\ncategory = 'fix'\ncrates = ['logforth-core']\ntext = 'Keep context.'\n";
        fs::write(dir.join("context.toml"), unrelated).unwrap();
        let path = dir.join("layouts.toml");
        fs::write(&path, "[[change]]\ncategory = 'feature'\ncrates = ['logforth-layout-json', 'logforth-layout-text']\ntext = 'Preserve quotes.'").unwrap();
        let ws = Workspace::from_dirs([
            ("logforth-core", "core"),
            ("logforth-layout-json", "layouts"),
            ("logforth-layout-text", "layouts"),
        ]);
        let mut rendered = String::new();
        render_entries(
            &mut rendered,
            &ws,
            vec![
                (Category::Fix, "Layout fix.", vec!["logforth-layout-json"]),
                (Category::Fix, "Core fix.", vec!["logforth-core"]),
                (Category::Fix, "Workspace fix.", vec![]),
            ],
        );
        assert_eq!(
            rendered,
            "\n### Bug fixes\n\n* Workspace fix.\n* **core**: Core fix.\n* **layout-json**: Layout fix.\n"
        );
        let run = |args: &[&str]| CommandChangelog::parse_from(args).execute(root, &ws);

        run(&[
            "x",
            "archive",
            "logforth-layout-json=0.5.1",
            "--date",
            "2026-12-20",
        ])
        .unwrap();
        let fragment: FragmentFile = read_toml(&path).unwrap();
        assert_eq!(fragment.change[0].crates, ["logforth-layout-text"]);
        assert_eq!(
            fs::read_to_string(dir.join("context.toml")).unwrap(),
            unrelated
        );
        let pending = run(&["x", "crate", "logforth-layout-text"]).unwrap();
        assert!(pending.contains("## Unreleased\n\n### New features\n\n* Preserve quotes."));
        run(&["x", "archive", "logforth-layout-text=0.6.0"]).unwrap();
        assert!(run(&["x", "archive", "logforth-core=1.0.0"]).is_err());
        assert!(
            run(&["x", "log", "--limit", "1"])
                .unwrap()
                .contains("## Pending release")
        );
        assert!(run(&["x", "release-date", "2026-12-19"]).is_err());
        run(&["x", "release-date", "2027-01-15"]).unwrap();
        run(&["x", "check"]).unwrap();

        assert!(!path.exists());
        assert!(dir.join(".gitkeep").is_file());
        assert_eq!(
            fs::read_to_string(dir.join("context.toml")).unwrap(),
            unrelated
        );
        let archive: ArchiveFile = read_toml(&root.join("changes/archive.toml")).unwrap();
        let [change] = archive.change.as_slice() else {
            panic!("expected a coalesced change")
        };
        assert_eq!(
            change.crates,
            BTreeMap::from([
                ("logforth-layout-text".into(), "0.6.0".into()),
                ("logforth-layout-json".into(), "0.5.1".into())
            ])
        );
        let log = run(&["x", "log"]).unwrap();
        let (newer, older) = log.split_once("## 2026-12-20").unwrap();
        assert!(newer.contains("## 2027-01-15\n\nReleased crates: `logforth-layout-text v0.6.0`.\n\n### New features\n\n* **layout-text**: Preserve quotes."));
        assert!(older.contains("* **layout-json**: Preserve quotes."));
        assert!(
            !run(&["x", "log", "--limit", "1"])
                .unwrap()
                .contains("## 2026-12-20")
        );
        let slice = run(&[
            "x",
            "crate",
            "logforth-layout-text",
            "--from",
            "0.5.0",
            "--to",
            "0.6.0",
        ])
        .unwrap();
        assert_eq!(
            slice,
            format!(
                "# Changelog (logforth-layout-text)\n\n## v0.6.0 (2027-01-15)\n\n### New features\n\n* Preserve quotes.\n{FOOTER}"
            )
        );
        assert!(
            !run(&["x", "crate", "logforth-layout-text", "--from", "0.6.0"])
                .unwrap()
                .contains("Preserve quotes.")
        );
        assert!(run(&["x", "crate", "missing"]).is_err());
        assert!(
            run(&[
                "x",
                "crate",
                "logforth-core",
                "--from",
                "1.0.0",
                "--to",
                "1.0.0"
            ])
            .is_err()
        );
    }

    #[test]
    fn check_rejects_invalid_archive_history() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("changes/unreleased")).unwrap();
        let ws = Workspace::from_dirs([]);
        let newest = "[[release]]\ndate = '2024-02-29'\n[release.crates]\nretired = '1.2.0'\n";
        for older in [
            "[[release]]\n[release.crates]\nretired = '1.1.0'",
            "[[release]]\ndate = '1900-02-29'\n[release.crates]\nretired = '1.1.0'",
            "[[release]]\ndate = '2024-03-01'\n[release.crates]\nretired = '1.1.0'",
            "[[release]]\ndate = '2024-02-28'\n[release.crates]\nretired = '1.2.0'",
            "[[release]]\ndate = '2024-02-28'\n[release.crates]\nretired = '1.3.0'",
            "[[release]]\ndate = '2024-02-28'\n[release.crates]\nretired = '1.1.0+build'",
            "[[change]]\ncategory = 'fix'\ntext = 'Fix.'\n[change.crates]\nretired = '1.1.0'",
        ] {
            fs::write(
                root.join("changes/archive.toml"),
                format!("{newest}{older}"),
            )
            .unwrap();
            assert!(
                CommandChangelog::parse_from(["x", "check"])
                    .execute(root, &ws)
                    .is_err(),
                "{older}"
            );
        }
        fs::write(root.join("changes/archive.toml"), newest).unwrap();
        let history = CommandChangelog::parse_from(["x", "crate", "retired"])
            .execute(root, &ws)
            .unwrap();
        assert!(
            history
                .contains("## v1.2.0 (2024-02-29)\n\nNo direct changes recorded for this crate.")
        );
    }
}
