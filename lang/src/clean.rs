//! Keeping an installed system lean: after building on the user's machine only what is needed stays.
//!   * the build tree of a package is deleted as soon as it is installed (builder, `--keep-build` keeps it)
//!   * `lang clean`     removes leftover build trees (and with --sources / --all the download caches)
//!   * `lang depclean`  removes packages that were only pulled in to build something (compilers, headers…)
//!   * `lang mark`      says which ones you want to keep (explicit) or let go (dependency)

use crate::{db, recipe::Recipe};
use anyhow::{bail, Context, Result};
use std::collections::{HashMap, HashSet};
use std::path::Path;

fn dir_size(p: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(p) else {
        return std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    };
    rd.flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => dir_size(&e.path()),
            Ok(m) => m.len(),
            _ => 0,
        })
        .sum()
}

fn mb(n: u64) -> String {
    format!("{:.1} MB", n as f64 / 1_048_576.0)
}

/// Delete leftover build trees; `sources` also the source tarball cache, `all` also downloaded packages.
pub fn clean(root: &Path, sources: bool, all: bool) -> Result<()> {
    let cache = root.join("var/cache/lang");
    let mut freed = 0;
    for (dir, wanted) in [
        ("build", true),
        ("sources", sources || all),
        ("pkgs", all),
        ("upgrade-stage", true),
        ("upgrade-recipe", true),
        ("rollback-copy", true),
    ] {
        let p = cache.join(dir);
        if wanted && p.exists() {
            freed += dir_size(&p);
            std::fs::remove_dir_all(&p).with_context(|| p.display().to_string())?;
        }
    }
    println!("cleaned {}", mb(freed));
    Ok(())
}

/// The packages that must stay: the explicit ones plus everything they need at run time.
pub fn needed(explicit: &[String], run_deps: &HashMap<String, Vec<String>>) -> HashSet<String> {
    let mut keep: HashSet<String> = HashSet::new();
    let mut todo: Vec<String> = explicit.to_vec();
    while let Some(p) = todo.pop() {
        if keep.insert(p.clone()) {
            todo.extend(run_deps.get(&p).cloned().unwrap_or_default());
        }
    }
    keep
}

pub fn depclean(root: &Path, apply: bool) -> Result<()> {
    let metas = db::list(root)?;
    let mut run_deps: HashMap<String, Vec<String>> = HashMap::new();
    for m in &metas {
        let r = db::pkg_dir(root, &m.name).join("recipe.toml");
        let deps = Recipe::load(&r)
            .map(|r| r.dependencies.run)
            .unwrap_or_default();
        run_deps.insert(m.name.clone(), deps);
    }
    let explicit: Vec<String> = metas
        .iter()
        .filter(|m| m.reason == db::REASON_EXPLICIT)
        .map(|m| m.name.clone())
        .collect();
    let keep = needed(&explicit, &run_deps);
    let mut gone: Vec<&db::Meta> = metas.iter().filter(|m| !keep.contains(&m.name)).collect();
    if gone.is_empty() {
        println!("nothing to remove: every installed package is needed");
        return Ok(());
    }
    let mut total = 0;
    println!("Installed only to build something, and not needed to run anything you installed:");
    for m in &gone {
        let size: u64 = db::get(root, &m.name)?
            .map(|p| {
                p.files
                    .iter()
                    .filter_map(|f| {
                        std::fs::metadata(root.join(f.path.trim_start_matches('/'))).ok()
                    })
                    .map(|m| m.len())
                    .sum()
            })
            .unwrap_or(0);
        total += size;
        println!(
            "  {:<22} {}-r{}  {}",
            m.name,
            m.version,
            m.release,
            mb(size)
        );
    }
    println!(
        "total {}   (keep one with: lang mark NAME explicit)",
        mb(total)
    );
    if !apply {
        println!("pretend run; remove them with: lang depclean --yes");
        return Ok(());
    }
    // remove the ones nobody else (still installed) lists as a dependency first
    while !gone.is_empty() {
        let names: HashSet<&str> = gone.iter().map(|m| m.name.as_str()).collect();
        let next = gone.iter().position(|m| {
            !gone.iter().any(|o| {
                o.name != m.name
                    && o.dependencies.iter().any(|d| d == &m.name)
                    && names.contains(o.name.as_str())
            })
        });
        let i = next.unwrap_or(0);
        let m = gone.remove(i);
        crate::cmd_remove(root, &m.name, true)?;
    }
    Ok(())
}

pub fn mark(root: &Path, name: &str, how: &str) -> Result<()> {
    let reason = match how {
        "explicit" => db::REASON_EXPLICIT,
        "dependency" => db::REASON_DEPENDENCY,
        _ => bail!("mark as 'explicit' (keep) or 'dependency' (depclean may remove it)"),
    };
    db::set_reason(root, name, reason)?;
    println!("{name}: {how}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needed_is_the_runtime_closure_of_the_explicit_packages() {
        let mut deps: HashMap<String, Vec<String>> = HashMap::new();
        deps.insert("app".into(), vec!["libfoo".into()]);
        deps.insert("libfoo".into(), vec!["musl".into()]);
        deps.insert("gcc".into(), vec!["binutils".into()]);
        let k = needed(&["app".into()], &deps);
        assert!(k.contains("app") && k.contains("libfoo") && k.contains("musl"));
        assert!(
            !k.contains("gcc") && !k.contains("binutils"),
            "build-only tools are not needed"
        );
        assert!(
            needed(&["app".into(), "gcc".into()], &deps).contains("binutils"),
            "marking gcc explicit keeps its runtime deps"
        );
    }
}
