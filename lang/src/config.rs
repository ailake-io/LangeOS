//! Global configuration from <root>/etc/lang/lang.toml (spec §3.2), the
//! analogue of Gentoo's make.conf + package.use. Missing file = empty config.

use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Debug, Default, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub build: Build,
    #[serde(default)]
    pub features: Features,
    #[serde(default)]
    pub update: Update,
}

/// `[update] url = "https://…"`: the binary repository `lang sync` / `lang upgrade` use.
#[derive(Debug, Default, Deserialize)]
pub struct Update {
    pub url: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct Build {
    pub jobs: Option<u32>,
    pub cflags: Option<String>,
    /// Keep the build tree after a successful install (default: delete it, only the installed files stay).
    #[serde(default)]
    pub keep: bool,
}

#[derive(Debug, Default, Deserialize)]
pub struct Features {
    #[serde(default)]
    pub global: Vec<String>,
    #[serde(default)]
    pub disabled: Vec<String>,
    #[serde(default)]
    pub package: BTreeMap<String, PackageFeatures>,
}

#[derive(Debug, Default, Deserialize)]
pub struct PackageFeatures {
    #[serde(default)]
    pub enabled: Vec<String>,
    #[serde(default)]
    pub disabled: Vec<String>,
}

impl Config {
    pub fn load(root: &Path) -> Result<Self> {
        let path = root.join("etc/lang/lang.toml");
        if !path.exists() {
            return Ok(Self::default());
        }
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading config {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("parsing config {}", path.display()))
    }

    /// Effective (enable, disable) feature sets for a package: global lists
    /// plus per-package overrides from the config, then CLI flags override
    /// the config (--features wins over config-disabled and vice versa).
    /// Within the config itself, `disabled` wins over enabled.
    pub fn package_features(
        &self,
        name: &str,
        cli_enable: &[String],
        cli_disable: &[String],
    ) -> (Vec<String>, Vec<String>) {
        let mut enable: BTreeSet<String> = self.features.global.iter().cloned().collect();
        let mut disable: BTreeSet<String> = self.features.disabled.iter().cloned().collect();
        if let Some(pkg) = self.features.package.get(name) {
            enable.extend(pkg.enabled.iter().cloned());
            disable.extend(pkg.disabled.iter().cloned());
        }
        for f in cli_enable {
            disable.remove(f);
            enable.insert(f.clone());
        }
        for f in cli_disable {
            enable.remove(f);
            disable.insert(f.clone());
        }
        (enable.into_iter().collect(), disable.into_iter().collect())
    }

    /// Environment variables made available to build steps. The global
    /// feature "hardened" (spec §3.7) appends PIE/SSP/FORTIFY/RELRO flags.
    pub fn build_env(&self) -> Vec<(String, String)> {
        let hardened = self.features.global.iter().any(|f| f == "hardened")
            && !self.features.disabled.iter().any(|f| f == "hardened");
        let mut cflags = self.build.cflags.clone().unwrap_or_default();
        let mut ldflags = String::new();
        if hardened {
            cflags += " -fPIE -fstack-protector-strong -D_FORTIFY_SOURCE=2";
            ldflags = "-pie -Wl,-z,relro,-z,now".to_string();
        }
        let mut env = Vec::new();
        if let Some(jobs) = self.build.jobs {
            env.push(("JOBS".to_string(), jobs.to_string()));
        }
        if !cflags.trim().is_empty() {
            env.push(("CFLAGS".to_string(), cflags.trim().to_string()));
        }
        if !ldflags.is_empty() {
            env.push(("LDFLAGS".to_string(), ldflags));
        }
        env
    }

    #[cfg(test)]
    fn hardened_for_test() -> Self {
        Config { features: Features { global: vec!["hardened".into()], ..Default::default() }, ..Default::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardened_adds_flags_and_disabled_wins() {
        let env: std::collections::HashMap<_, _> = Config::hardened_for_test().build_env().into_iter().collect();
        assert!(env["CFLAGS"].contains("-fstack-protector-strong"));
        assert!(env["LDFLAGS"].contains("relro"));
        let mut c = Config::hardened_for_test();
        c.features.disabled.push("hardened".into());
        assert!(c.build_env().is_empty());
    }
}
