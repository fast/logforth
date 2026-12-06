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
    packages: BTreeMap<String, u8>,
}

impl Workspace {
    pub fn load(root: &Path) -> Result<Self, String> {
        let metadata = MetadataCommand::new()
            .manifest_path(root.join("Cargo.toml"))
            .no_deps()
            .exec()
            .map_err(|e| e.to_string())?;
        let mut packages = BTreeMap::new();
        for package in metadata
            .workspace_packages()
            .into_iter()
            .filter(|p| p.publish.as_ref().is_none_or(|r| !r.is_empty()))
        {
            let dir = package
                .manifest_path
                .parent()
                .unwrap()
                .strip_prefix(&metadata.workspace_root)
                .map_err(|e| e.to_string())?;
            packages.insert(
                package.name.to_string(),
                group(dir.iter().next().unwrap_or("")),
            );
        }
        Ok(Self { packages })
    }

    #[cfg(test)]
    pub fn from_dirs(entries: impl IntoIterator<Item = (&'static str, &'static str)>) -> Self {
        Self {
            packages: entries
                .into_iter()
                .map(|(name, dir)| (name.to_owned(), group(dir)))
                .collect(),
        }
    }

    pub fn contains(&self, name: &str) -> bool {
        self.packages.contains_key(name)
    }

    pub fn package_names(&self) -> BTreeSet<String> {
        self.packages.keys().cloned().collect()
    }

    pub fn sort_key<'a>(&self, name: &'a str) -> (u8, &'a str) {
        (self.packages.get(name).copied().unwrap_or(7), name)
    }
}

fn group(dir: &str) -> u8 {
    match dir {
        "core" => 0,
        "logforth" => 1,
        "layouts" => 2,
        "appenders" => 3,
        "filters" => 4,
        "diagnostics" => 5,
        "bridges" => 6,
        _ => 7,
    }
}

pub fn short_crate_label(name: &str) -> &str {
    name.strip_prefix("logforth-").unwrap_or(name)
}
