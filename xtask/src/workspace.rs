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

use cargo_metadata::DependencyKind;
use cargo_metadata::MetadataCommand;
use semver::Version;
use semver::VersionReq;

const PRIVATE_WORKSPACE_DEPS: &[(&str, &str)] = &[("logforth-layout-logfmt", "logforth-logfmt")];

pub(crate) struct PublishablePackage {
    pub(crate) name: String,
    pub(crate) version: Version,
    pub(crate) manifest_path: PathBuf,
    pub(crate) rel_dir: String,
    pub(crate) public_deps: Vec<String>,
    pub(crate) private_deps: Vec<String>,
    pub(crate) publish_order_deps: Vec<String>,
}

pub(crate) struct WorkspaceGraph {
    pub(crate) packages: BTreeMap<String, PublishablePackage>,
    pub(crate) rust_version: Option<String>,
}

impl WorkspaceGraph {
    pub(crate) fn load(root: &Path) -> Result<Self, String> {
        let manifest = root.join("Cargo.toml");
        let source =
            fs::read_to_string(&manifest).map_err(|e| format!("{}: {e}", manifest.display()))?;
        let doc: toml::Table =
            toml::from_str(&source).map_err(|e| format!("{}: {e}", manifest.display()))?;
        let rust_version = doc
            .get("workspace")
            .and_then(|v| v.get("package"))
            .and_then(|v| v.get("rust-version"))
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        let metadata = MetadataCommand::new()
            .manifest_path(manifest)
            .no_deps()
            .exec()
            .map_err(|e| e.to_string())?;
        let packages: Vec<_> = metadata
            .workspace_packages()
            .into_iter()
            .filter(|p| {
                p.publish
                    .as_ref()
                    .is_none_or(|registries| !registries.is_empty())
            })
            .collect();
        let names: BTreeSet<_> = packages.iter().map(|p| p.name.as_str()).collect();
        let mut result = Vec::new();
        for pkg in packages {
            let name = pkg.name.as_str();
            let mut public = BTreeSet::new();
            let mut private = BTreeSet::new();
            let mut order = BTreeSet::new();
            for dep in &pkg.dependencies {
                if dep.path.is_none() || !names.contains(dep.name.as_str()) {
                    continue;
                }
                if dep.kind != DependencyKind::Development || dep.req != VersionReq::STAR {
                    order.insert(dep.name.clone());
                }
                if dep.kind == DependencyKind::Normal {
                    if PRIVATE_WORKSPACE_DEPS.contains(&(name, dep.name.as_str())) {
                        private.insert(dep.name.clone());
                    } else {
                        public.insert(dep.name.clone());
                    }
                }
            }
            let dir = pkg
                .manifest_path
                .parent()
                .unwrap()
                .strip_prefix(&metadata.workspace_root)
                .map_err(|e| e.to_string())?;
            result.push(PublishablePackage {
                name: name.to_owned(),
                version: pkg.version.clone(),
                manifest_path: pkg.manifest_path.clone().into_std_path_buf(),
                rel_dir: dir
                    .components()
                    .map(|c| c.as_str())
                    .collect::<Vec<_>>()
                    .join("/"),
                public_deps: public.into_iter().collect(),
                private_deps: private.into_iter().collect(),
                publish_order_deps: order.into_iter().collect(),
            });
        }
        Ok(Self::new(result, rust_version))
    }

    pub(crate) fn new(packages: Vec<PublishablePackage>, rust_version: Option<String>) -> Self {
        Self {
            packages: packages.into_iter().map(|p| (p.name.clone(), p)).collect(),
            rust_version,
        }
    }

    pub(crate) fn topological_publish_order(
        &self,
        selected: &BTreeSet<String>,
    ) -> Result<Vec<String>, String> {
        let mut incoming = BTreeMap::new();
        let mut dependents = BTreeMap::<&str, Vec<&str>>::new();
        let mut ready = BTreeSet::new();
        for name in selected {
            let pkg = self
                .packages
                .get(name)
                .ok_or_else(|| format!("unknown crate {name}"))?;
            let mut count = 0;
            for dep in &pkg.publish_order_deps {
                if selected.contains(dep) {
                    dependents.entry(dep).or_default().push(name);
                    count += 1;
                }
            }
            incoming.insert(name.as_str(), count);
            if count == 0 {
                ready.insert(publish_tier_key(name));
            }
        }
        let mut order = Vec::new();
        while let Some((_, name)) = ready.pop_first() {
            order.push(name.to_owned());
            if let Some(children) = dependents.get(name) {
                for child in children {
                    let count = incoming.get_mut(child).unwrap();
                    *count -= 1;
                    if *count == 0 {
                        ready.insert(publish_tier_key(child));
                    }
                }
            }
        }
        if order.len() != selected.len() {
            return Err("cycle among selected publish dependencies".into());
        }
        Ok(order)
    }
}

pub(crate) fn crate_sort_key(name: &str) -> (u8, &str) {
    let group = match name {
        "logforth-core" => 0,
        "logforth" => 1,
        n if n.starts_with("logforth-layout-") => 2,
        n if n.starts_with("logforth-append-") => 3,
        n if n.starts_with("logforth-filter-") => 4,
        n if n.starts_with("logforth-diagnostic-") => 5,
        n if n.starts_with("logforth-bridge-") => 6,
        _ => 7,
    };
    (group, name)
}

pub(crate) fn publish_tier_key(name: &str) -> (u8, &str) {
    let tier = match crate_sort_key(name).0 {
        7 => 0,
        0 => 1,
        1 => 3,
        _ => 2,
    };
    (tier, name)
}

pub(crate) fn short_crate_label(name: &str) -> &str {
    name.strip_prefix("logforth-").unwrap_or(name)
}
