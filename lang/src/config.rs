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
    /// `legacy` verifies the LangeOS INDEX signature; `tuf` uses a pinned TUF root and role metadata.
    #[serde(default)]
    pub protocol: UpdateProtocol,
}

#[derive(Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateProtocol {
    #[default]
    Legacy,
    Tuf,
}

#[derive(Debug, Deserialize)]
pub struct Build {
    pub jobs: Option<u32>,
    /// Cap compiler parallelism based on the host's available memory.
    #[serde(default = "default_memory_per_job_mb")]
    pub memory_per_job_mb: u64,
    pub cflags: Option<String>,
    /// Keep the build tree after a successful install (default: delete it, only the installed files stay).
    #[serde(default)]
    pub keep: bool,
}

fn default_memory_per_job_mb() -> u64 {
    1536
}

impl Default for Build {
    fn default() -> Self {
        Self {
            jobs: None,
            memory_per_job_mb: default_memory_per_job_mb(),
            cflags: None,
            keep: false,
        }
    }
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
        let detected_cpus = std::thread::available_parallelism()
            .map(|n| n.get() as u32)
            .unwrap_or(1)
            .min(cgroup_cpu_limit().unwrap_or(u32::MAX));
        let jobs = self.build.jobs.unwrap_or(detected_cpus);
        let total_mb = available_memory_mb().unwrap_or(2048);
        let memory_jobs = (total_mb / self.build.memory_per_job_mb.max(256))
            .max(1)
            .min(u32::MAX as u64) as u32;
        env.push((
            "JOBS".to_string(),
            jobs.min(detected_cpus).min(memory_jobs).max(1).to_string(),
        ));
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
        Config {
            features: Features {
                global: vec!["hardened".into()],
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

fn available_memory_mb() -> Option<u64> {
    let host_kb = std::fs::read_to_string("/proc/meminfo")
        .ok()?
        .lines()
        .find_map(|l| {
            l.strip_prefix("MemAvailable:")
                .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
        })?;
    let host = host_kb / 1024;
    let cgroup_limit = std::fs::read_to_string("/sys/fs/cgroup/memory.max")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|v| *v < u64::MAX / 2)
        .or_else(|| {
            std::fs::read_to_string("/sys/fs/cgroup/memory/memory.limit_in_bytes")
                .ok()?
                .trim()
                .parse::<u64>()
                .ok()
                .filter(|v| *v < u64::MAX / 2)
        });
    let cgroup_available = cgroup_limit.map(|limit| {
        let used = std::fs::read_to_string("/sys/fs/cgroup/memory.current")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .or_else(|| {
                std::fs::read_to_string("/sys/fs/cgroup/memory/memory.usage_in_bytes")
                    .ok()?
                    .trim()
                    .parse::<u64>()
                    .ok()
            })
            .unwrap_or(0);
        limit.saturating_sub(used) / (1024 * 1024)
    });
    Some(cgroup_available.map(|n| n.min(host)).unwrap_or(host))
}

fn cgroup_cpu_limit() -> Option<u32> {
    let v2 = std::fs::read_to_string("/sys/fs/cgroup/cpu.max")
        .ok()
        .and_then(|values| {
            let mut parts = values.split_whitespace();
            Some((
                parts.next()?.parse::<u64>().ok()?,
                parts.next()?.parse::<u64>().ok()?,
            ))
        });
    let (quota, period) = v2.or_else(|| {
        let quota = std::fs::read_to_string("/sys/fs/cgroup/cpu/cpu.cfs_quota_us")
            .ok()?
            .trim()
            .parse::<i64>()
            .ok()?;
        if quota <= 0 {
            return None;
        }
        let period = std::fs::read_to_string("/sys/fs/cgroup/cpu/cpu.cfs_period_us")
            .ok()?
            .trim()
            .parse::<u64>()
            .ok()?;
        Some((quota as u64, period))
    })?;
    if quota == 0 || period == 0 {
        return None;
    }
    Some(quota.div_ceil(period).max(1).min(u32::MAX as u64) as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardened_adds_flags_and_disabled_wins() {
        let env: std::collections::HashMap<_, _> = Config::hardened_for_test()
            .build_env()
            .into_iter()
            .collect();
        assert!(env["CFLAGS"].contains("-fstack-protector-strong"));
        assert!(env["LDFLAGS"].contains("relro"));
        let mut c = Config::hardened_for_test();
        c.features.disabled.push("hardened".into());
        let plain: std::collections::HashMap<_, _> = c.build_env().into_iter().collect();
        assert!(!plain.contains_key("CFLAGS") && !plain.contains_key("LDFLAGS"));
        assert!(plain.contains_key("JOBS"));
    }

    #[test]
    fn build_jobs_are_capped_by_available_memory() {
        let mut c = Config::default();
        c.build.jobs = Some(64);
        c.build.memory_per_job_mb = u64::MAX;
        let env: std::collections::HashMap<_, _> = c.build_env().into_iter().collect();
        assert_eq!(env["JOBS"], "1");
    }
}
