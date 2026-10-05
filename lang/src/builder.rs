use crate::recipe::Recipe;
use crate::{fetch, sandbox};
use anyhow::{bail, Context, Result};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Where a package's build tree lives: <root>/var/cache/lang/build/<name>-<version>.
pub fn build_dir(root: &Path, recipe: &Recipe) -> PathBuf {
    root.join("var/cache/lang/build").join(format!("{}-{}", recipe.package.name, recipe.package.version))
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
    std::fs::create_dir_all(&work)?;
    std::fs::create_dir_all(&staging)?;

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

    let abs_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    // Where the root lives must not leak into the binaries (two builds in different roots would
    // differ): map the build dir and the root to fixed names. gcc applies the last matching map, so
    // the longer (build dir) goes last.
    let abs_base = std::fs::canonicalize(&base).unwrap_or_else(|_| base.clone());
    let repro = format!("-ffile-prefix-map={}=/lang-root -ffile-prefix-map={}=/build", abs_root.display(), abs_base.display());
    let cflags = match extra_env.iter().find(|(k, _)| k == "CFLAGS") {
        Some((_, v)) => format!("{v} {repro}"),
        None => format!("-O2 {repro}"),
    };
    for step in &recipe.build.steps {
        println!("  $ {}", step);
        let mut cmd = sandbox::command(step, &abs_root, &base, recipe.build.network);
        cmd.current_dir(&cwd)
            .env("DESTDIR", &staging)
            .env("FEATURE_FLAGS", feature_flags)
            .env("LANG_ROOT", &abs_root)
            // deterministic inputs: embedded dates, locale, timezone and the kernel's build identity
            .env("SOURCE_DATE_EPOCH", REPRO_EPOCH)
            .env("TZ", "UTC")
            .env("LC_ALL", "C")
            .env("KBUILD_BUILD_USER", "lang")
            .env("KBUILD_BUILD_HOST", "langeos")
            .env("KBUILD_BUILD_TIMESTAMP", "Thu Jan  1 00:00:00 UTC 2026")
            .envs(extra_env.iter().filter(|(k, _)| k != "CFLAGS").map(|(k, v)| (k, v)))
            .env("CFLAGS", &cflags);
        if let Some(f) = &source_file {
            cmd.env("LANG_SOURCE", f);
        }
        let output = cmd
            .output()
            .with_context(|| format!("running build step: {}", step))?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !stdout.trim().is_empty() {
            print!("{}", stdout);
        }
        if !output.status.success() {
            bail!(
                "build step failed with {}: {}\nstderr:\n{}",
                output.status,
                step,
                stderr
            );
        }
        if !stderr.trim().is_empty() {
            eprint!("{}", stderr);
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
        // Pure-Rust xz decoder (lzma-rs) so the musl-target build needs no
        // system liblzma. Decompresses to memory: fine for source tarballs.
        let mut input = std::io::BufReader::new(file);
        let mut data = Vec::new();
        lzma_rs::xz_decompress(&mut input, &mut data)
            .map_err(|e| anyhow::anyhow!("xz decompression of {} failed: {}", name, e))?;
        Box::new(std::io::Cursor::new(data))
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
    tar::Archive::new(reader).unpack(dest)?;
    Ok(())
}

/// Tarballs conventionally contain a single top-level directory; if so, build
/// steps run inside it.
fn single_dir(dir: &Path) -> Result<Option<PathBuf>> {
    let entries: Vec<std::fs::DirEntry> = std::fs::read_dir(dir)?
        .collect::<std::io::Result<_>>()?;
    if entries.len() == 1 && entries[0].path().is_dir() {
        Ok(Some(entries[0].path()))
    } else {
        Ok(None)
    }
}
