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
use std::path::Path;

use cargo_metadata::MetadataCommand;

pub struct Workspace {
    order: Vec<String>,
    ranks: BTreeMap<String, usize>,
}

impl Workspace {
    pub fn load(root: &Path) -> Result<Self, String> {
        let metadata = MetadataCommand::new()
            .manifest_path(root.join("Cargo.toml"))
            .no_deps()
            .exec()
            .map_err(|e| e.to_string())?;
        let packages: BTreeMap<_, _> = metadata
            .workspace_packages()
            .into_iter()
            .filter(|p| p.publish.as_ref().is_none_or(|r| !r.is_empty()))
            .map(|p| (p.name.as_str(), p))
            .collect();
        let mut dependents = BTreeMap::<&str, Vec<&str>>::new();
        let mut indegrees = BTreeMap::new();
        let mut ready = BTreeSet::new();
        for (&name, package) in &packages {
            let dependencies: BTreeSet<_> = package
                .dependencies
                .iter()
                .filter(|dep| {
                    dep.path.is_some()
                        && dep.name != name
                        && packages.contains_key(dep.name.as_str())
                })
                .map(|dep| dep.name.as_str())
                .collect();
            indegrees.insert(name, dependencies.len());
            if dependencies.is_empty() {
                ready.insert(name.to_owned());
            }
            for dependency in dependencies {
                dependents.entry(dependency).or_default().push(name);
            }
        }
        let mut order = Vec::new();
        while let Some(name) = ready.pop_first() {
            if let Some(children) = dependents.get(name.as_str()) {
                for &child in children {
                    let degree = indegrees.get_mut(child).unwrap();
                    *degree -= 1;
                    if *degree == 0 {
                        ready.insert(child.to_owned());
                    }
                }
            }
            order.push(name);
        }
        if order.len() != packages.len() {
            return Err("dependency cycle detected among publishable workspace crates".into());
        }
        let ranks = order
            .iter()
            .enumerate()
            .map(|(i, name)| (name.clone(), i))
            .collect();
        Ok(Self { order, ranks })
    }

    pub fn contains(&self, name: &str) -> bool {
        self.ranks.contains_key(name)
    }

    pub fn packages_in_order(&self) -> &[String] {
        &self.order
    }

    pub fn sort_key<'a>(&self, name: &'a str) -> (usize, &'a str) {
        (self.ranks.get(name).copied().unwrap_or(usize::MAX), name)
    }
}

pub fn short_crate_label(name: &str) -> &str {
    name.strip_prefix("logforth-").unwrap_or(name)
}
