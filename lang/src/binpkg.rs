//! Binary packages (`.lang`): a zstd-compressed tar holding `.LANG/{meta.toml,recipe.toml,manifest}`
//! followed by the package's files with their exact modes (setuid included) and root ownership. The
//! manifest lists every file with its sha256; `unpack` refuses anything that does not match it, and
//! anything outside the staging directory. The signed repository INDEX covers the whole file's hash.

use crate::db::{self, FileEntry, FileKind};
use crate::fetch::sha256_file;
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};

pub const FORMAT: u32 = 1;
/// Fixed timestamp for every entry: the same installed files always pack to the same bytes.
const MTIME: u64 = 1_767_225_600;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PkgMeta {
    pub format: u32,
    pub name: String,
    pub version: String,
    pub release: u32,
    pub arch: String,
    pub description: String,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub apk_provides: Vec<String>,
}

#[derive(Debug)]
pub struct Unpacked {
    pub meta: PkgMeta,
    pub recipe: String,
    pub files: Vec<FileEntry>,
}

/// A fresh 0700 directory with an unpredictable name (create_dir fails on anything pre-existing).
pub fn private_tmp_dir(prefix: &str) -> Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    for attempt in 0..100u32 {
        let d =
            std::env::temp_dir().join(format!("{prefix}-{}-{nanos}-{attempt}", std::process::id()));
        match std::fs::DirBuilder::new().mode(0o700).create(&d) {
            Ok(()) => return Ok(d),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    bail!("cannot create a private temporary directory")
}

pub fn arch() -> &'static str {
    std::env::consts::ARCH
}

pub fn file_name(m: &PkgMeta) -> String {
    format!("{}-{}-r{}-{}.lang", m.name, m.version, m.release, m.arch)
}

fn manifest_text(files: &[FileEntry]) -> String {
    let mut s = String::new();
    for f in files {
        match &f.kind {
            FileKind::Dir => s.push_str(&format!("d {}\n", f.path)),
            FileKind::File { sha256 } => s.push_str(&format!("f {} {}\n", sha256, f.path)),
            FileKind::Symlink { target } => s.push_str(&format!("l {} {}\n", target, f.path)),
        }
    }
    s
}

fn parse_manifest(text: &str) -> Result<Vec<FileEntry>> {
    let mut v = Vec::new();
    for line in text.lines().filter(|l| !l.is_empty()) {
        let mut p = line.splitn(3, ' ');
        let (kind, a, b) = (p.next(), p.next(), p.next());
        let (path, kind) = match (kind, a, b) {
            (Some("d"), Some(path), None) => (path, FileKind::Dir),
            (Some("f"), Some(h), Some(path)) => (
                path,
                FileKind::File {
                    sha256: h.to_string(),
                },
            ),
            (Some("l"), Some(t), Some(path)) => (
                path,
                FileKind::Symlink {
                    target: t.to_string(),
                },
            ),
            _ => bail!("bad manifest line: {line}"),
        };
        ensure!(
            path.starts_with('/') && !path.split('/').any(|c| c == ".."),
            "unsafe manifest path: {path}"
        );
        v.push(FileEntry {
            path: path.to_string(),
            kind,
        });
    }
    Ok(v)
}

fn header(meta: &std::fs::Metadata) -> tar::Header {
    let mut h = tar::Header::new_gnu();
    h.set_metadata_in_mode(meta, tar::HeaderMode::Complete);
    h.set_uid(0);
    h.set_gid(0);
    h.set_mtime(MTIME);
    h
}

fn text_entry<W: std::io::Write>(b: &mut tar::Builder<W>, name: &str, text: &str) -> Result<()> {
    let mut h = tar::Header::new_gnu();
    h.set_size(text.len() as u64);
    h.set_mode(0o644);
    h.set_uid(0);
    h.set_gid(0);
    h.set_mtime(MTIME);
    b.append_data(&mut h, name, text.as_bytes())?;
    Ok(())
}

/// Pack an installed package from `root` into `<out_dir>/<name>-<ver>-r<rel>-<arch>.lang`. The manifest
/// is computed from the files as they are on disk now.
pub fn pack(root: &Path, name: &str, out_dir: &Path) -> Result<PathBuf> {
    let pkg = db::get(root, name)?.with_context(|| format!("package '{name}' is not installed"))?;
    let recipe_text =
        std::fs::read_to_string(db::pkg_dir(root, name).join("recipe.toml")).unwrap_or_default();
    let recipe = toml::from_str::<crate::recipe::Recipe>(&recipe_text).ok();
    let meta = PkgMeta {
        format: FORMAT,
        name: pkg.meta.name.clone(),
        version: pkg.meta.version.clone(),
        release: pkg.meta.release,
        arch: arch().to_string(),
        description: recipe
            .as_ref()
            .map(|r| r.package.description.clone())
            .unwrap_or_default(),
        features: pkg.meta.features.clone(),
        dependencies: pkg.meta.dependencies.clone(),
        apk_provides: recipe.map(|r| r.package.apk_provides).unwrap_or_default(),
    };

    let mut files = Vec::new();
    let mut entries: Vec<&FileEntry> = pkg.files.iter().collect();
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    for f in &entries {
        let rel = Path::new(f.path.trim_start_matches('/'));
        crate::ensure_parent_within_root(root, rel)?;
        let disk = root.join(rel);
        files.push(match &f.kind {
            FileKind::Dir => FileEntry {
                path: f.path.clone(),
                kind: FileKind::Dir,
            },
            FileKind::File { .. } => FileEntry {
                path: f.path.clone(),
                kind: FileKind::File {
                    sha256: sha256_file(&disk)?,
                },
            },
            FileKind::Symlink { .. } => FileEntry {
                path: f.path.clone(),
                kind: FileKind::Symlink {
                    target: std::fs::read_link(&disk)?.to_string_lossy().into_owned(),
                },
            },
        });
    }

    std::fs::create_dir_all(out_dir)?;
    let out = out_dir.join(file_name(&meta));
    write_package_atomically(&out, |file| {
        let enc = zstd::stream::write::Encoder::new(file, 12)?;
        let mut b = tar::Builder::new(enc);
        text_entry(&mut b, ".LANG/meta.toml", &toml::to_string_pretty(&meta)?)?;
        text_entry(&mut b, ".LANG/recipe.toml", &recipe_text)?;
        text_entry(&mut b, ".LANG/manifest", &manifest_text(&files))?;
        for f in &files {
            let rel = f.path.trim_start_matches('/');
            let relative = Path::new(rel);
            crate::ensure_parent_within_root(root, relative)?;
            let disk = root.join(relative);
            let md =
                std::fs::symlink_metadata(&disk).with_context(|| format!("missing {}", f.path))?;
            let mut h = header(&md);
            match &f.kind {
                FileKind::Dir => b.append_data(&mut h, rel, std::io::empty())?,
                FileKind::File { .. } => b.append_data(&mut h, rel, std::fs::File::open(&disk)?)?,
                FileKind::Symlink { target } => b.append_link(&mut h, rel, target)?,
            }
        }
        b.into_inner()?.finish()?.sync_all()?;
        Ok(())
    })?;
    Ok(out)
}

fn write_package_atomically(
    out: &Path,
    write_package: impl FnOnce(std::fs::File) -> Result<()>,
) -> Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let tmp = out.with_extension(format!(
        "lang.{}.{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    let result = write_package(file).and_then(|()| Ok(std::fs::rename(&tmp, out)?));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn safe(path: &Path) -> bool {
    path.components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

/// Extract `file` into `staging` (which must be empty/new) and verify it against its manifest.
pub fn unpack(file: &Path, staging: &Path) -> Result<Unpacked> {
    std::fs::create_dir_all(staging)?;
    let dec = zstd::stream::read::Decoder::new(
        std::fs::File::open(file).with_context(|| file.display().to_string())?,
    )?;
    let mut ar = tar::Archive::new(dec);
    ar.set_preserve_permissions(true);
    ar.set_preserve_ownerships(false);
    let (mut meta, mut recipe, mut manifest) = (None, None, None);
    for e in ar.entries()? {
        let mut e = e?;
        let path = e.path()?.into_owned();
        ensure!(safe(&path), "unsafe path in package: {}", path.display());
        let kind = e.header().entry_type();
        let text = |e: &mut tar::Entry<_>| -> Result<String> {
            let mut s = String::new();
            std::io::Read::read_to_string(e, &mut s)?;
            Ok(s)
        };
        if let Ok(rest) = path.strip_prefix(".LANG") {
            match rest.to_str() {
                Some("meta.toml") => meta = Some(toml::from_str::<PkgMeta>(&text(&mut e)?)?),
                Some("recipe.toml") => recipe = Some(text(&mut e)?),
                Some("manifest") => manifest = Some(parse_manifest(&text(&mut e)?)?),
                other => bail!("unknown package metadata entry {other:?}"),
            }
            continue;
        }
        ensure!(
            kind.is_file() || kind.is_dir() || kind.is_symlink(),
            "unsupported entry type for {}",
            path.display()
        );
        ensure!(
            e.unpack_in(staging)?,
            "entry escapes the staging directory: {}",
            path.display()
        );
    }
    let meta = meta.context("package has no .LANG/meta.toml")?;
    ensure!(
        meta.format == FORMAT,
        "unsupported package format {}",
        meta.format
    );
    let files = manifest.context("package has no manifest")?;

    // every manifest entry must exist exactly as declared, and nothing else may be present
    let mut declared = std::collections::HashSet::new();
    for f in &files {
        let disk = staging.join(f.path.trim_start_matches('/'));
        declared.insert(disk.clone());
        match &f.kind {
            FileKind::Dir => ensure!(disk.is_dir(), "missing directory {}", f.path),
            FileKind::File { sha256 } => {
                ensure!(
                    disk.is_file() && !disk.is_symlink(),
                    "missing file {}",
                    f.path
                );
                ensure!(
                    &sha256_file(&disk)? == sha256,
                    "hash mismatch for {}",
                    f.path
                );
            }
            FileKind::Symlink { target } => {
                ensure!(
                    std::fs::read_link(&disk)
                        .map(|t| t.to_string_lossy() == target.as_str())
                        .unwrap_or(false),
                    "bad symlink {}",
                    f.path
                );
            }
        }
    }
    fn walk(dir: &Path, declared: &std::collections::HashSet<PathBuf>) -> Result<()> {
        for e in std::fs::read_dir(dir)? {
            let p = e?.path();
            ensure!(
                declared.contains(&p),
                "file not in the manifest: {}",
                p.display()
            );
            if p.is_dir() && !p.is_symlink() {
                walk(&p, declared)?;
            }
        }
        Ok(())
    }
    walk(staging, &declared)?;
    Ok(Unpacked {
        meta,
        recipe: recipe.unwrap_or_default(),
        files,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lang-bp-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A root with one installed package "demo" (a setuid binary, a config, a symlink).
    pub fn demo_root(tag: &str, version: &str) -> PathBuf {
        let root = tmp(tag);
        for d in ["usr/bin", "etc"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(root.join("usr/bin/demo"), format!("binary {version}")).unwrap();
        std::fs::set_permissions(
            root.join("usr/bin/demo"),
            std::fs::Permissions::from_mode(0o4755),
        )
        .unwrap();
        std::fs::write(root.join("etc/demo.conf"), format!("conf {version}\n")).unwrap();
        std::fs::set_permissions(
            root.join("etc/demo.conf"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        std::os::unix::fs::symlink("demo", root.join("usr/bin/demo-link")).unwrap();
        let recipe = tmp(&format!("{tag}-recipe")).join("recipe.toml");
        std::fs::write(&recipe, format!("[package]\nname=\"demo\"\nversion=\"{version}\"\ndescription=\"d\"\nlicense=\"MIT\"\napk_provides=[\"cmd:demo\"]\n[build]\nsteps=[\"true\"]\n")).unwrap();
        let sha = |p: &str| sha256_file(&root.join(p)).unwrap();
        let files = vec![
            FileEntry {
                path: "/etc".into(),
                kind: FileKind::Dir,
            },
            FileEntry {
                path: "/etc/demo.conf".into(),
                kind: FileKind::File {
                    sha256: sha("etc/demo.conf"),
                },
            },
            FileEntry {
                path: "/usr".into(),
                kind: FileKind::Dir,
            },
            FileEntry {
                path: "/usr/bin".into(),
                kind: FileKind::Dir,
            },
            FileEntry {
                path: "/usr/bin/demo".into(),
                kind: FileKind::File {
                    sha256: sha("usr/bin/demo"),
                },
            },
            FileEntry {
                path: "/usr/bin/demo-link".into(),
                kind: FileKind::Symlink {
                    target: "demo".into(),
                },
            },
        ];
        let meta = db::Meta {
            name: "demo".into(),
            version: version.into(),
            release: 1,
            installed_at: 0,
            features: vec![],
            dependencies: vec![],
            reason: "explicit".into(),
        };
        db::record_install(&root, &recipe, &meta, &files).unwrap();
        root
    }

    #[test]
    fn failed_package_write_preserves_previous_output_and_removes_partial_file() {
        use std::io::Write;
        let dir = tmp("package-write-failure");
        let out = dir.join("demo.lang");
        std::fs::write(&out, b"previous package").unwrap();

        let error = write_package_atomically(&out, |mut file| {
            file.write_all(b"partial package")?;
            // Linux /dev/full returns ENOSPC without filling the host disk.
            std::fs::File::options()
                .write(true)
                .open("/dev/full")?
                .write_all(b"remaining bytes")?;
            Ok(())
        })
        .unwrap_err();
        let io = error.downcast_ref::<std::io::Error>().unwrap();
        assert_eq!(io.kind(), std::io::ErrorKind::StorageFull);
        assert_eq!(std::fs::read(&out).unwrap(), b"previous package");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn pack_unpack_roundtrip_keeps_modes_and_is_deterministic() {
        let root = demo_root("rt", "1.0");
        let out = tmp("rt-out");
        let a = pack(&root, "demo", &out).unwrap();
        assert!(a
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("demo-1.0-r1-"));
        let first = std::fs::read(&a).unwrap();
        let b = pack(&root, "demo", &out).unwrap();
        assert_eq!(
            first,
            std::fs::read(&b).unwrap(),
            "same files must pack to the same bytes"
        );
        let stage = tmp("rt-stage");
        let u = unpack(&a, &stage).unwrap();
        assert_eq!(u.meta.name, "demo");
        assert_eq!(u.meta.apk_provides, vec!["cmd:demo".to_string()]);
        assert_eq!(
            std::fs::metadata(stage.join("usr/bin/demo"))
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            0o4755,
            "setuid survives"
        );
        assert_eq!(
            std::fs::metadata(stage.join("etc/demo.conf"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::read_link(stage.join("usr/bin/demo-link"))
                .unwrap()
                .to_str()
                .unwrap(),
            "demo"
        );
        assert_eq!(u.files.len(), 6);
    }

    #[test]
    fn a_tampered_or_incomplete_package_is_rejected() {
        let root = demo_root("bad", "1.0");
        let out = tmp("bad-out");
        let good = pack(&root, "demo", &out).unwrap();
        // rebuild the archive with a wrong hash in the manifest
        let stage = tmp("bad-stage");
        let u = unpack(&good, &stage).unwrap();
        let build = |manifest: String, extra: Option<(&str, &str)>| -> PathBuf {
            let path = out.join("evil.lang");
            let enc = zstd::stream::write::Encoder::new(std::fs::File::create(&path).unwrap(), 3)
                .unwrap()
                .auto_finish();
            let mut b = tar::Builder::new(enc);
            text_entry(
                &mut b,
                ".LANG/meta.toml",
                &toml::to_string_pretty(&u.meta).unwrap(),
            )
            .unwrap();
            text_entry(&mut b, ".LANG/manifest", &manifest).unwrap();
            let mut h = tar::Header::new_gnu();
            h.set_size(5);
            h.set_mode(0o644);
            b.append_data(&mut h, "etc/demo.conf", &b"hello"[..])
                .unwrap();
            if let Some((p, c)) = extra {
                let mut h = tar::Header::new_gnu();
                h.set_size(c.len() as u64);
                h.set_mode(0o644);
                b.append_data(&mut h, p, c.as_bytes()).unwrap();
            }
            b.into_inner().unwrap();
            path
        };
        let wrong = build(
            "f 0000000000000000000000000000000000000000000000000000000000000000 /etc/demo.conf\n"
                .into(),
            None,
        );
        assert!(unpack(&wrong, &tmp("bad-s1"))
            .unwrap_err()
            .to_string()
            .contains("hash mismatch"));
        let right = sha256_file(&stage.join("etc/demo.conf")).unwrap();
        let _ = right;
        let hello_sha = {
            let t = tmp("bad-h");
            std::fs::write(t.join("x"), "hello").unwrap();
            sha256_file(&t.join("x")).unwrap()
        };
        let extra = build(
            format!("f {hello_sha} /etc/demo.conf\n"),
            Some(("etc/hidden", "x")),
        );
        assert!(unpack(&extra, &tmp("bad-s2"))
            .unwrap_err()
            .to_string()
            .contains("not in the manifest"));
        // no manifest path may climb out
        assert!(parse_manifest("f 00 /etc/../../x\n").is_err());
        assert!(parse_manifest("f 00 relative\n").is_err());
    }
}
