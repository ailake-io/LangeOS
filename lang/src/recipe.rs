use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Deserialize)]
pub struct Recipe {
    pub package: Package,
    pub source: Option<Source>,
    #[serde(default)]
    pub dependencies: Dependencies,
    pub build: Build,
    #[serde(default)]
    pub features: Features,
}

#[derive(Debug, Deserialize)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub description: String,
    pub license: String,
    /// apk dependency names (e.g. "so:libc.musl-x86_64.so.1") this package satisfies;
    /// lang then registers a virtual stanza in the apk db so apk never reinstalls it.
    #[serde(default)]
    pub apk_provides: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct Source {
    pub url: String,
    pub sha256: String,
}

#[derive(Debug, Default, Deserialize)]
pub struct Dependencies {
    #[serde(default)]
    pub build: Vec<String>,
    #[serde(default)]
    pub run: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct Build {
    pub steps: Vec<String>,
    /// Opt out of the network cut-off (e.g. cargo fetching crates).
    #[serde(default)]
    pub network: bool,
}

#[derive(Debug, Default, Deserialize)]
pub struct Features {
    #[serde(default)]
    pub default: Vec<String>,
    #[serde(flatten)]
    pub flags: BTreeMap<String, Feature>,
}

#[derive(Debug, Deserialize)]
pub struct Feature {
    #[serde(default)]
    pub dependencies: Vec<String>,
    pub configure: Option<String>,
}

impl Recipe {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading recipe {}", path.display()))?;
        let recipe: Recipe =
            toml::from_str(&text).with_context(|| format!("parsing recipe {}", path.display()))?;
        Ok(recipe)
    }

    pub fn all_deps(&self) -> Vec<String> {
        let mut deps: Vec<String> = Vec::new();
        for dep in self.dependencies.build.iter().chain(self.dependencies.run.iter()) {
            if !deps.contains(dep) {
                deps.push(dep.clone());
            }
        }
        deps
    }
}
