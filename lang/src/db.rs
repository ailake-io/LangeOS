use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const REASON_EXPLICIT: &str = "explicit";
pub const REASON_DEPENDENCY: &str = "dependency";

fn one() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meta {
    pub name: String,
    pub version: String,
    #[serde(default = "one")]
    pub release: u32,
    pub installed_at: u64,
    pub features: Vec<String>,
    pub dependencies: Vec<String>,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum FileKind {
    File { sha256: String },
    Symlink { target: String },
    Dir,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub path: String,
    pub kind: FileKind,
}

pub struct InstalledPackage {
    pub meta: Meta,
    pub files: Vec<FileEntry>,
}

fn db_dir(root: &Path) -> PathBuf {
    root.join("var/db/lang")
}

pub fn pkg_dir(root: &Path, name: &str) -> PathBuf {
    db_dir(root).join(name)
}

fn world_path(root: &Path) -> PathBuf {
    db_dir(root).join("world")
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn record_install(
    root: &Path,
    recipe_path: &Path,
    meta: &Meta,
    files: &[FileEntry],
) -> Result<()> {
    let dir = pkg_dir(root, &meta.name);
    std::fs::create_dir_all(&dir)?;
    let recipe = std::fs::read(recipe_path)?;
    let metadata = toml::to_string_pretty(meta)?;
    let mut manifest = String::new();
    for f in files {
        match &f.kind {
            FileKind::File { sha256 } => {
                manifest.push_str(&format!("f {} {}\n", sha256, f.path));
            }
            FileKind::Symlink { target } => {
                manifest.push_str(&format!("l {} {}\n", target, f.path));
            }
            FileKind::Dir => {
                manifest.push_str(&format!("d {}\n", f.path));
            }
        }
    }
    write_atomic(&dir.join("recipe.toml"), &recipe)?;
    write_atomic(&dir.join("files"), manifest.as_bytes())?;
    if meta.reason == REASON_EXPLICIT {
        add_world(root, &meta.name)?;
    }
    // Publish the version last, after its recipe and manifest are durable.
    write_atomic(&dir.join("meta"), metadata.as_bytes())?;
    Ok(())
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    let parent = path.parent().context("database path has no parent")?;
    let permissions = match std::fs::metadata(path) {
        Ok(metadata) => metadata.permissions(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::fs::Permissions::from_mode(0o666)
        }
        Err(error) => return Err(error.into()),
    };
    let mut file = tempfile::Builder::new()
        .permissions(permissions)
        .tempfile_in(parent)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    std::fs::File::open(parent)?.sync_all()?;
    Ok(())
}

pub fn get(root: &Path, name: &str) -> Result<Option<InstalledPackage>> {
    let dir = pkg_dir(root, name);
    if !dir.is_dir() {
        return Ok(None);
    }
    let meta: Meta = toml::from_str(
        &std::fs::read_to_string(dir.join("meta"))
            .with_context(|| format!("reading meta for {}", name))?,
    )?;
    let mut files = Vec::new();
    let manifest = dir.join("files");
    if manifest.exists() {
        for line in std::fs::read_to_string(manifest)?.lines() {
            let mut parts = line.splitn(3, ' ');
            match (parts.next(), parts.next(), parts.next()) {
                (Some("d"), Some(path), None) => files.push(FileEntry {
                    path: path.to_string(),
                    kind: FileKind::Dir,
                }),
                (Some("f"), Some(sha256), Some(path)) => files.push(FileEntry {
                    path: path.to_string(),
                    kind: FileKind::File {
                        sha256: sha256.to_string(),
                    },
                }),
                (Some("l"), Some(target), Some(path)) => files.push(FileEntry {
                    path: path.to_string(),
                    kind: FileKind::Symlink {
                        target: target.to_string(),
                    },
                }),
                _ => {}
            }
        }
    }
    Ok(Some(InstalledPackage { meta, files }))
}

pub fn list(root: &Path) -> Result<Vec<Meta>> {
    let mut out = Vec::new();
    let dir = db_dir(root);
    if !dir.is_dir() {
        return Ok(out);
    }
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            if let Some(pkg) = get(root, &entry_name(&path))? {
                out.push(pkg.meta);
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn entry_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub fn remove_entry(root: &Path, name: &str) -> Result<()> {
    let dir = pkg_dir(root, name);
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    remove_world(root, name)?;
    Ok(())
}

pub fn world(root: &Path) -> Result<Vec<String>> {
    let path = world_path(root);
    if !path.exists() {
        return Ok(Vec::new());
    }
    Ok(std::fs::read_to_string(path)?
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect())
}

fn write_world(root: &Path, names: &[String]) -> Result<()> {
    std::fs::create_dir_all(db_dir(root))?;
    write_atomic(&world_path(root), (names.join("\n") + "\n").as_bytes())?;
    Ok(())
}

pub(crate) fn add_world(root: &Path, name: &str) -> Result<()> {
    let mut names = world(root)?;
    if !names.iter().any(|n| n == name) {
        names.push(name.to_string());
        names.sort();
        write_world(root, &names)?;
    }
    Ok(())
}

fn remove_world(root: &Path, name: &str) -> Result<()> {
    let mut names = world(root)?;
    names.retain(|n| n != name);
    if world_path(root).exists() {
        write_world(root, &names)?;
    }
    Ok(())
}

/// Change why a package is installed ("explicit" = you asked for it, "dependency" = pulled in).
pub fn set_reason(root: &Path, name: &str, reason: &str) -> Result<()> {
    let meta_path = pkg_dir(root, name).join("meta");
    let text = std::fs::read_to_string(&meta_path)
        .with_context(|| format!("package '{name}' is not installed"))?;
    let mut meta: Meta = toml::from_str(&text)?;
    meta.reason = reason.to_string();
    write_atomic(&meta_path, toml::to_string_pretty(&meta)?.as_bytes())?;
    if reason == REASON_EXPLICIT {
        add_world(root, name)?;
    } else {
        remove_world(root, name)?;
    }
    Ok(())
}

/// Register `name` (installed in `from`) in the database of another root, as an explicit package:
/// images carry the lang database so `lang upgrade` works on the installed system.
pub fn copy_entry(from: &Path, to: &Path, name: &str) -> Result<()> {
    let src = pkg_dir(from, name);
    let dst = pkg_dir(to, name);
    std::fs::create_dir_all(&dst)?;
    for f in ["meta", "files", "recipe.toml"] {
        std::fs::copy(src.join(f), dst.join(f)).with_context(|| format!("copying {name}/{f}"))?;
    }
    set_reason(to, name, REASON_EXPLICIT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_failure_does_not_publish_new_version() {
        let root = crate::binpkg::tests::demo_root("db-commit-failure", "1.0");
        let dir = pkg_dir(&root, "demo");
        let mut meta = get(&root, "demo").unwrap().unwrap().meta;
        meta.version = "2.0".to_owned();
        std::fs::remove_file(dir.join("files")).unwrap();
        std::fs::create_dir(dir.join("files")).unwrap();

        assert!(record_install(&root, &dir.join("recipe.toml"), &meta, &[]).is_err());
        let stored: Meta =
            toml::from_str(&std::fs::read_to_string(dir.join("meta")).unwrap()).unwrap();
        assert_eq!(stored.version, "1.0");
        std::fs::remove_dir_all(root).unwrap();
    }
}
