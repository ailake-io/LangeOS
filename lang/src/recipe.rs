use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;

fn one() -> u32 {
    1
}

#[derive(Debug, Deserialize)]
pub struct Recipe {
    pub package: Package,
    pub source: Option<Source>,
    #[serde(default)]
    pub extra_sources: BTreeMap<String, Source>,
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
    /// Rebuild counter for the same upstream version (hardening/recipe changes): bump it to ship an update.
    #[serde(default = "one")]
    pub release: u32,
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
        for dep in self
            .dependencies
            .build
            .iter()
            .chain(self.dependencies.run.iter())
        {
            if !deps.contains(dep) {
                deps.push(dep.clone());
            }
        }
        deps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../lang-repo/core")
    }

    fn recipes() -> Vec<(std::path::PathBuf, Recipe)> {
        let mut v = Vec::new();
        for e in std::fs::read_dir(repo()).unwrap() {
            let dir = e.unwrap().path();
            if dir.join("recipe.toml").exists() {
                let r = Recipe::load(&dir.join("recipe.toml"))
                    .unwrap_or_else(|e| panic!("{}: {e:#}", dir.display()));
                v.push((dir, r));
            }
        }
        v
    }

    #[test]
    fn every_repo_recipe_is_well_formed() {
        let all = recipes();
        assert!(all.len() >= 20, "repo looks empty: {}", all.len());
        for (dir, r) in &all {
            assert_eq!(
                r.package.name,
                dir.file_name().unwrap().to_str().unwrap(),
                "name must match its directory"
            );
            assert!(
                !r.build.steps.is_empty(),
                "{} has no build steps",
                r.package.name
            );
            for d in r.all_deps() {
                assert!(
                    repo().join(&d).join("recipe.toml").exists(),
                    "{} depends on missing package {d}",
                    r.package.name
                );
            }
            if let Some(s) = &r.source {
                assert!(
                    s.sha256.len() == 64 && s.sha256.chars().all(|c| c.is_ascii_hexdigit()),
                    "bad sha256 in {}",
                    r.package.name
                );
                // a source shipped inside the repo must match its pinned hash (catches a stale pack.sh run)
                if !s.url.contains("://") {
                    let got = crate::fetch::sha256_file(&dir.join(&s.url)).unwrap();
                    assert_eq!(
                        got, s.sha256,
                        "{}: {} does not match its pinned sha256",
                        r.package.name, s.url
                    );
                }
            }
        }
    }

    #[test]
    fn every_package_resolves_without_cycles() {
        for (_, r) in recipes() {
            crate::resolver::resolve(&repo(), &r.package.name, &[], &[])
                .unwrap_or_else(|e| panic!("{}: {e:#}", r.package.name));
        }
    }
}
