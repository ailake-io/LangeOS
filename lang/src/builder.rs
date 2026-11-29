use crate::recipe::Recipe;
use crate::{fetch, sandbox};
use anyhow::{bail, Context, Result};
use std::io::Read;
use std::path::{Path, PathBuf};

const MAX_EXTRACTED_BYTES: u64 = 16 * 1024 * 1024 * 1024;
const MAX_DECOMPRESSED_TAR_BYTES: u64 = MAX_EXTRACTED_BYTES + 1024 * 1024 * 1024;
const MAX_ARCHIVE_ENTRIES: usize = 1_000_000;

/// Where a package's build tree lives: <root>/var/cache/lang/build/<name>-<version>.
pub fn build_dir(root: &Path, recipe: &Recipe) -> PathBuf {
    root.join("var/cache/lang/build").join(format!(
        "{}-{}",
        recipe.package.name, recipe.package.version
    ))
}

/// Delete the build tree after a successful install: only the installed files stay on the machine.
pub fn cleanup(root: &Path, recipe: &Recipe) {
    let _ = std::fs::remove_dir_all(build_dir(root, recipe));
}

/// 2026-01-01T00:00:00Z: the fixed "build time" every recipe sees (compilers and tools that honour
/// SOURCE_DATE_EPOCH embed it instead of the wall clock, so two builds can match bit for bit).
const REPRO_EPOCH: &str = "1767225600";

/// Extract the source (if any), run the build steps with DESTDIR pointing at
/// a staging dir, and return the staging dir. Nothing outside
/// <root>/var/cache/lang/build is touched.
pub fn build(
    root: &Path,
    recipe: &Recipe,
    recipe_dir: &Path,
    feature_flags: &str,
    extra_env: &[(String, String)],
) -> Result<PathBuf> {
    let name = &recipe.package.name;
    let base = root
        .join("var/cache/lang/build")
        .join(format!("{}-{}", name, recipe.package.version));
    if base.exists() {
        std::fs::remove_dir_all(&base)?;
    }
    let work = base.join("src");
    let staging = base.join("staging");
    let build_home = base.join("home");
    let build_tmp = base.join("tmp");
    let build_var_tmp = base.join("var-tmp");
    std::fs::create_dir_all(&work)?;
    std::fs::create_dir_all(&staging)?;
    std::fs::create_dir_all(&build_home)?;
    std::fs::create_dir_all(&build_tmp)?;
    std::fs::create_dir_all(&build_var_tmp)?;

    let mut source_file: Option<PathBuf> = None;
    let cwd = if let Some(source) = &recipe.source {
        let cache_dir = root.join("var/cache/lang/sources");
        let fetched = fetch::fetch_source(source, recipe_dir, &cache_dir)?;
        if is_archive(&fetched) {
            extract(&fetched, &work)?;
            source_file = Some(fetched);
            single_dir(&work)?.unwrap_or_else(|| work.clone())
        } else {
            // Raw file source (e.g. cacert.pem): no extraction; the path is
            // exposed to build steps as $LANG_SOURCE.
            source_file = Some(fetched);
            work.clone()
        }
    } else {
        work.clone()
    };

    // Verify auxiliary sources before entering the network-isolated build.
    let cache_dir = root.join("var/cache/lang/sources");
    for (filename, source) in &recipe.extra_sources {
        let mut components = Path::new(filename).components();
        anyhow::ensure!(
            matches!(components.next(), Some(std::path::Component::Normal(name)) if name == std::ffi::OsStr::new(filename))
                && components.next().is_none(),
            "invalid extra source filename: {filename}"
        );
        let fetched = fetch::fetch_source(source, recipe_dir, &cache_dir)?;
        let mut file = std::fs::File::open(fetched)?;
        let mut output = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(cwd.join(filename))?;
        std::io::copy(&mut file, &mut output)?;
    }

    let abs_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let abs_base = std::fs::canonicalize(&base).unwrap_or_else(|_| base.clone());
    let abs_cwd = std::fs::canonicalize(&cwd).unwrap_or_else(|_| cwd.clone());
    sandbox::ensure_available()?;
    let isolated = sandbox::isolation_enabled();
    let runtime_root = if isolated {
        PathBuf::from("/run/lang-root")
    } else {
        abs_root.clone()
    };
    let runtime_base = if isolated {
        PathBuf::from("/run/lang-build")
    } else {
        abs_base.clone()
    };
    let repro = format!(
        "-ffile-prefix-map={}=/lang-root -ffile-prefix-map={}=/build",
        runtime_root.display(),
        runtime_base.display()
    );
    let cflags = match extra_env.iter().find(|(k, _)| k == "CFLAGS") {
        Some((_, v)) => format!("{v} {repro}"),
        None => format!("-O2 {repro}"),
    };
    let path = format!(
        "{}/usr/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin",
        runtime_root.display()
    );
    for step in &recipe.build.steps {
        println!("  $ {}", step);
        let started = std::time::Instant::now();
        let mut cmd = sandbox::command(step, &abs_root, &abs_base, &abs_cwd, recipe.build.network);
        cmd.env_clear()
            .env("PATH", &path)
            .env("HOME", runtime_base.join("home"))
            .env("TMPDIR", runtime_base.join("tmp"))
            .env("DESTDIR", runtime_base.join("staging"))
            .env("FEATURE_FLAGS", feature_flags)
            .env("LANG_ROOT", &runtime_root)
            // deterministic inputs: embedded dates, locale, timezone and the kernel's build identity
            .env("SOURCE_DATE_EPOCH", REPRO_EPOCH)
            .env("TZ", "UTC")
            .env("LC_ALL", "C")
            .env("KBUILD_BUILD_USER", "lang")
            .env("KBUILD_BUILD_HOST", "langeos")
            .env("KBUILD_BUILD_TIMESTAMP", "Thu Jan  1 00:00:00 UTC 2026")
            .envs(
                extra_env
                    .iter()
                    .filter(|(k, _)| k != "CFLAGS")
                    .map(|(k, v)| (k, v)),
            )
            .env("CFLAGS", &cflags);
        if let Some(f) = &source_file {
            let source = if isolated {
                let abs_source = std::fs::canonicalize(f).unwrap_or_else(|_| f.clone());
                abs_source
                    .strip_prefix(&abs_root)
                    .map(|rel| Path::new("/run/lang-root").join(rel))
                    .unwrap_or(abs_source)
            } else {
                f.clone()
            };
            cmd.env("LANG_SOURCE", source);
        }
        let status = cmd
            .status()
            .with_context(|| format!("running build step: {}", step))?;
        if !status.success() {
            bail!("build step failed with {}: {}", status, step);
        }
        if std::env::var("LANG_TIMINGS").as_deref() == Ok("1") {
            eprintln!(
                "build timing: {:.2}s — {}",
                started.elapsed().as_secs_f64(),
                step
            );
        }
    }

    Ok(staging)
}

fn is_archive(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    name.ends_with(".tar")
        || name.ends_with(".tar.gz")
        || name.ends_with(".tgz")
        || name.ends_with(".tar.bz2")
        || name.ends_with(".tbz2")
        || name.ends_with(".tar.xz")
        || name.ends_with(".txz")
        || name.ends_with(".tar.zst")
        || name.ends_with(".tar.zstd")
}

fn extract(tarball: &Path, dest: &Path) -> Result<()> {
    let name = tarball
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let file = std::fs::File::open(tarball)?;
    let reader: Box<dyn Read> = if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        Box::new(flate2::read::GzDecoder::new(file))
    } else if name.ends_with(".tar.bz2") || name.ends_with(".tbz2") {
        Box::new(bzip2::read::BzDecoder::new(file))
    } else if name.ends_with(".tar.xz") || name.ends_with(".txz") {
        // Decompress to disk rather than RAM: kernel and toolchain archives can
        // expand to multiple gigabytes on low-memory build hosts.
        let mut input = std::io::BufReader::new(file);
        let unpacked = dest.parent().unwrap_or(dest).join("source-unpacked.tar");
        use std::os::unix::fs::OpenOptionsExt;
        let mut output = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&unpacked)?;
        let decompressed = lzma_rs::xz_decompress(
            &mut input,
            &mut LimitedWriter {
                inner: &mut output,
                written: 0,
                limit: MAX_DECOMPRESSED_TAR_BYTES,
            },
        );
        if let Err(e) = decompressed {
            let _ = std::fs::remove_file(&unpacked);
            return Err(anyhow::anyhow!(
                "xz decompression of {} failed: {}",
                name,
                e
            ));
        }
        drop(output);
        let f = std::fs::File::open(&unpacked)?;
        let result = unpack_archive(f, dest);
        let _ = std::fs::remove_file(unpacked);
        result?;
        return Ok(());
    } else if name.ends_with(".tar.zst") || name.ends_with(".tar.zstd") {
        Box::new(zstd::stream::read::Decoder::new(file)?)
    } else if name.ends_with(".tar") {
        Box::new(file)
    } else {
        bail!(
            "unsupported archive '{}': supported formats are .tar, .tar.gz, .tar.bz2, .tar.xz, .tar.zst",
            name
        );
    };
    unpack_archive(reader, dest)
}

struct LimitedWriter<W> {
    inner: W,
    written: u64,
    limit: u64,
}

impl<W: std::io::Write> std::io::Write for LimitedWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let remaining = self.limit.saturating_sub(self.written);
        if remaining == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "decompressed archive exceeds the 17 GiB limit",
            ));
        }
        let allowed = buf.len().min(remaining.min(buf.len() as u64) as usize);
        let n = self.inner.write(&buf[..allowed])?;
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

fn unpack_archive<R: Read>(reader: R, dest: &Path) -> Result<()> {
    let mut archive = tar::Archive::new(reader);
    let mut expanded = 0u64;
    let mut count = 0usize;
    for entry in archive.entries()? {
        let mut entry = entry?;
        count += 1;
        anyhow::ensure!(
            count <= MAX_ARCHIVE_ENTRIES,
            "archive contains too many entries"
        );
        expanded = expanded
            .checked_add(entry.size())
            .context("archive expanded size overflow")?;
        anyhow::ensure!(
            expanded <= MAX_EXTRACTED_BYTES,
            "archive exceeds the 16 GiB extracted size limit"
        );
        let path = entry.path()?.into_owned();
        ensure_safe_archive_path(&path, 0)?;
        if entry.header().entry_type().is_symlink() || entry.header().entry_type().is_hard_link() {
            if let Some(target) = entry.link_name()? {
                // Symlinks are relative to their containing directory; hard links
                // are rooted at the archive. Neither may escape the extraction tree.
                ensure_safe_archive_path(
                    &target,
                    if entry.header().entry_type().is_symlink() {
                        path.parent().map(path_depth).unwrap_or(0)
                    } else {
                        0
                    },
                )?;
            }
        }
        anyhow::ensure!(
            entry.unpack_in(dest)?,
            "archive entry escapes extraction directory: {}",
            path.display()
        );
    }
    Ok(())
}

fn path_depth(path: &Path) -> usize {
    path.components()
        .filter(|c| matches!(c, std::path::Component::Normal(_)))
        .count()
}

fn ensure_safe_archive_path(path: &Path, initial_depth: usize) -> Result<()> {
    let mut depth = initial_depth;
    for component in path.components() {
        match component {
            std::path::Component::Normal(_) => depth += 1,
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir if depth > 0 => depth -= 1,
            std::path::Component::ParentDir
            | std::path::Component::RootDir
            | std::path::Component::Prefix(_) => {
                bail!(
                    "unsafe absolute or escaping path in source archive: {}",
                    path.display()
                )
            }
        }
    }
    Ok(())
}

/// Tarballs conventionally contain a single top-level directory; if so, build
/// steps run inside it.
fn single_dir(dir: &Path) -> Result<Option<PathBuf>> {
    let entries: Vec<std::fs::DirEntry> =
        std::fs::read_dir(dir)?.collect::<std::io::Result<_>>()?;
    if entries.len() == 1 && entries[0].path().is_dir() {
        Ok(Some(entries[0].path()))
    } else {
        Ok(None)
    }
}

#[cfg(test)]
mod archive_tests {
    use super::*;

    #[test]
    fn archive_path_validation_rejects_parent_traversal() {
        assert!(ensure_safe_archive_path(Path::new("../escaped"), 0).is_err());
        assert!(ensure_safe_archive_path(Path::new("dir/../../escaped"), 0).is_err());
        assert!(ensure_safe_archive_path(Path::new("/absolute"), 0).is_err());
    }

    #[test]
    fn extraction_rejects_symlink_targets_outside_tree() {
        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        header.set_link_name("../../outside").unwrap();
        header.set_cksum();
        builder
            .append_data(&mut header, "dir/link", std::io::empty())
            .unwrap();
        let bytes = builder.into_inner().unwrap();
        let base = std::env::temp_dir().join(format!("lang-tar-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("out")).unwrap();
        assert!(unpack_archive(std::io::Cursor::new(bytes), &base.join("out")).is_err());
        assert!(!base.join("outside").exists());
        std::fs::remove_dir_all(base).unwrap();
    }
}
