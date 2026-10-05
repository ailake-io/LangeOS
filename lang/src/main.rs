mod apkdb;
mod binpkg;
mod builder;
mod clean;
mod config;
mod doctor;
mod db;
mod features;
mod fetch;
mod image;
mod index;
mod recipe;
mod resolver;
mod sandbox;
mod update;
mod version;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};

#[derive(Parser)]
#[command(name = "lang", version, about = "LangeOS source-based package manager")]
struct Cli {
    /// Root directory prefixed to every path (DESTDIR-style). Never use "/"
    /// outside a dedicated test environment in this development phase.
    #[arg(long, global = true, default_value = "/")]
    root: PathBuf,

    /// Recipe repository directory (tree of <name>/recipe.toml).
    #[arg(long, global = true)]
    repo: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Resolve dependencies, fetch, verify, build and install a package
    Install {
        name: String,
        /// Extra features to enable (target package only)
        #[arg(long)]
        features: Vec<String>,
        /// Features to disable
        #[arg(long = "no-features")]
        no_features: Vec<String>,
        /// Keep the build tree after installing (default: delete it)
        #[arg(long)]
        keep_build: bool,
    },
    /// Delete leftover build trees (and with --sources / --all the download caches)
    Clean {
        #[arg(long)]
        sources: bool,
        #[arg(long)]
        all: bool,
    },
    /// Remove packages that were only installed to build something (shows the list unless --yes)
    Depclean {
        #[arg(long)]
        yes: bool,
    },
    /// Mark a package explicit (keep it) or dependency (depclean may remove it)
    Mark { name: String, how: String },
    /// Remove a package and its tracked files
    Remove {
        name: String,
        /// Skip the reverse-dependency check
        #[arg(long)]
        force: bool,
    },
    /// Search packages in the recipe repository
    Search { term: String },
    /// Show recipe metadata and installation status
    Info { name: String },
    /// List installed packages
    List,
    /// Fetch and verify the signed update index (binary repository); without [update] url: verify the local recipe INDEX
    Sync,
    /// List and install updates of installed packages (you choose what: names, --only, --except, --security, --all)
    Upgrade {
        /// Packages to upgrade (default: ask)
        names: Vec<String>,
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
        #[arg(long, value_delimiter = ',')]
        except: Vec<String>,
        /// Only updates marked as security fixes
        #[arg(long)]
        security: bool,
        /// Every available update except held packages
        #[arg(long)]
        all: bool,
        /// Only list what is available
        #[arg(long)]
        check: bool,
    },
    /// Install packages from the signed binary repository (e.g. the graphical kernel, an edition's session)
    Get { names: Vec<String> },
    /// Reinstall the copy of a package saved before its last upgrade
    Rollback { name: String },
    /// Keep a package at its current version during upgrades (--release to undo)
    Hold {
        name: String,
        #[arg(long)]
        release: bool,
    },
    /// Pack an installed package into a binary .lang file
    Pack {
        name: String,
        #[arg(long, default_value = ".")]
        out: PathBuf,
    },
    /// Build the INDEX of a binary repository directory (pkgs/*.lang); sign it with minisign afterwards
    RepoIndex {
        dir: PathBuf,
        #[arg(long)]
        serial: u64,
        #[arg(long, default_value_t = 30)]
        expires_days: u64,
        /// Packages whose update is a security fix
        #[arg(long, value_delimiter = ',')]
        security: Vec<String>,
    },
    /// Build deployment images from installed packages (docker, wsl, qcow2)
    Image {
        #[command(subcommand)]
        action: ImageCmd,
    },
    /// Check the host for the tools, headers and sandbox support the builds need
    Doctor,
    /// Print the INDEX of the recipe repository (sign it with minisign -> INDEX.minisig)
    Index,
    /// Re-verify SHA-256 hashes of installed files
    Verify { name: Option<String> },
}

#[derive(Subcommand)]
enum ImageCmd {
    /// Build one target from <images>/<target>.toml
    Build {
        #[arg(long)]
        target: String,
        #[arg(long)]
        out: Option<PathBuf>,
        /// Directory with <target>.toml manifests (default: <repo>/../images)
        #[arg(long)]
        images: Option<PathBuf>,
        /// Create this administrator (wheel/doas) so the first-boot wizard is skipped
        #[arg(long)]
        user: Option<String>,
        /// crypt(3) hash for --user, e.g. `mkpasswd -m sha512`
        #[arg(long)]
        password_hash: Option<String>,
        /// SSH public key for --user (or root when there is no user); dropbear then refuses passwords
        #[arg(long)]
        ssh_key: Option<PathBuf>,
        #[arg(long)]
        hostname: Option<String>,
        /// lang binary for the target architecture (aarch64 images)
        #[arg(long)]
        lang_bin: Option<PathBuf>,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let root = &cli.root;
    let repo = cli
        .repo
        .clone()
        .unwrap_or_else(|| root.join("etc/lang/repos/core"));

    match cli.command {
        Commands::Install {
            name,
            features,
            no_features,
            keep_build,
        } => cmd_install(root, &repo, &name, &features, &no_features, keep_build),
        Commands::Clean { sources, all } => clean::clean(root, sources, all),
        Commands::Depclean { yes } => clean::depclean(root, yes),
        Commands::Mark { name, how } => clean::mark(root, &name, &how),
        Commands::Remove { name, force } => cmd_remove(root, &name, force),
        Commands::Search { term } => cmd_search(&repo, &term),
        Commands::Info { name } => cmd_info(root, &repo, &name),
        Commands::List => cmd_list(root),
        Commands::Sync => {
            if config::Config::load(root)?.update.url.is_some() {
                update::sync(root).map(|_| ())
            } else {
                if index::verify(root, &repo)? {
                    println!("sync: INDEX signature OK");
                }
                cmd_sync(&repo)
            }
        }
        Commands::Upgrade { names, only, except, security, all, check } => {
            update::upgrade(root, &update::Selection { names, only, except, security, all, check })
        }
        Commands::Get { names } => update::get(root, &names),
        Commands::Rollback { name } => update::rollback(root, &name),
        Commands::Hold { name, release } => update::hold(root, &name, !release),
        Commands::Pack { name, out } => {
            let f = binpkg::pack(root, &name, &out)?;
            println!("{}", f.display());
            Ok(())
        }
        Commands::RepoIndex { dir, serial, expires_days, security } => {
            print!("{}", update::build_repo_index(&dir, serial, expires_days, &security)?);
            Ok(())
        }
        Commands::Image { action: ImageCmd::Build { target, out, images, user, password_hash, ssh_key, hostname, lang_bin } } => {
            let images = images.unwrap_or_else(|| repo.join("../images"));
            let prov = image::Provision { user: user.as_deref(), password_hash: password_hash.as_deref(), ssh_key: ssh_key.as_deref(), hostname: hostname.as_deref() };
            image::build(root, &images, &target, out, &prov, lang_bin.as_deref())
        }
        Commands::Doctor => {
            if doctor::run() > 0 {
                std::process::exit(1);
            }
            Ok(())
        }
        Commands::Index => {
            print!("{}", index::generate(&repo)?);
            Ok(())
        }
        Commands::Verify { name } => cmd_verify(root, name.as_deref()),
    }
}

fn cmd_install(
    root: &Path,
    repo: &Path,
    name: &str,
    enable: &[String],
    disable: &[String],
    keep_build: bool,
) -> Result<()> {
    index::verify(root, repo)?;
    let cfg = config::Config::load(root)?;
    let (target_enable, target_disable) = cfg.package_features(name, enable, disable);
    let plan = resolver::resolve(repo, name, &target_enable, &target_disable)?;

    let target = plan
        .iter()
        .find(|n| n.recipe.package.name == name)
        .expect("resolver always includes the target");
    for f in enable.iter().chain(disable.iter()) {
        if !target.recipe.features.flags.contains_key(f) {
            bail!("unknown feature '{}' for package '{}'", f, name);
        }
    }

    let build_env = cfg.build_env();
    let total = plan.len();
    for (i, node) in plan.iter().enumerate() {
        let pkg = &node.recipe.package;
        let is_target = pkg.name == name;
        if db::get(root, &pkg.name)?.is_some() {
            println!("[{}/{}] {}-{} already installed, skipping", i + 1, total, pkg.name, pkg.version);
            continue;
        }
        if apkdb::load(root)?.names.contains(&pkg.name) {
            bail!("{} is managed by apk; run `apk del {}` before `lang install`", pkg.name, pkg.name);
        }
        println!("[{}/{}] installing {}-{}", i + 1, total, pkg.name, pkg.version);

        let (en, dis) = if is_target {
            (target_enable.clone(), target_disable.clone())
        } else {
            cfg.package_features(&pkg.name, &[], &[])
        };
        let resolved = features::resolve(&node.recipe, &en, &dis)?;

        let recipe_dir = node.path.parent().unwrap();
        let staging = builder::build(root, &node.recipe, recipe_dir, &resolved.flags, &build_env)?;
        let files = install_staging(root, &staging)?;

        let mut owners: std::collections::HashMap<String, String> = std::collections::HashMap::new();
        for meta in db::list(root)? {
            if meta.name == pkg.name {
                continue;
            }
            if let Some(installed) = db::get(root, &meta.name)? {
                for f in installed.files {
                    if !matches!(f.kind, db::FileKind::Dir) {
                        owners.insert(f.path, meta.name.clone());
                    }
                }
            }
        }
        for f in &files {
            if matches!(f.kind, db::FileKind::Dir) {
                continue;
            }
            if let Some(owner) = owners.get(&f.path) {
                println!(
                    "  warning: {} also owned by {}, overwriting",
                    f.path, owner
                );
            }
        }

        let meta = db::Meta {
            name: pkg.name.clone(),
            version: pkg.version.clone(),
            release: pkg.release,
            installed_at: db::now_unix(),
            features: resolved.enabled,
            dependencies: node.deps.clone(),
            reason: if is_target {
                db::REASON_EXPLICIT.to_string()
            } else {
                db::REASON_DEPENDENCY.to_string()
            },
        };
        db::record_install(root, &node.path, &meta, &files)?;
        apkdb::register(root, &pkg.name, &pkg.version, &pkg.apk_provides)?;
        println!("  installed {} file(s)", files.len());
        // a successful install leaves only the installed files: drop the (often huge) build tree
        if !(keep_build || cfg.build.keep) {
            builder::cleanup(root, &node.recipe);
        }
    }
    Ok(())
}

/// Copy everything from the staging dir into <root> and build the manifest.
/// Three passes — dirs, then files, then symlinks — because the root may
/// contain symlinks to directories (merged-usr `lib -> usr/lib`): a staging
/// dir must merge through it, and symlink parents must exist first.
pub(crate) fn install_staging(root: &Path, staging: &Path) -> Result<Vec<db::FileEntry>> {
    let mut items = Vec::new();
    collect_staging(staging, staging, &mut items)?;

    // Refuse before touching the rootfs if apk already owns any of these files.
    let apk = apkdb::load(root)?;
    for (rel, item) in &items {
        if matches!(item, StageItem::File | StageItem::Symlink(_)) {
            if let Some(owner) = apk.files.get(&format!("/{}", rel.to_string_lossy())) {
                bail!("/{} is owned by apk package {}; `apk del {}` first", rel.to_string_lossy(), owner, owner);
            }
        }
    }

    let mut files = Vec::new();
    // Pass 1: directories (with permissions, e.g. /tmp 1777). Skip if the
    // destination already exists (including as a symlink into the rootfs).
    for (rel, item) in &items {
        if let StageItem::Dir(perms) = item {
            let dest = root.join(rel);
            if dest.symlink_metadata().is_err() {
                std::fs::create_dir_all(&dest)
                    .with_context(|| format!("create_dir_all {}", dest.display()))?;
            }
            if dest.is_dir() {
                std::fs::set_permissions(&dest, perms.clone())?;
            }
            files.push(db::FileEntry {
                path: format!("/{}", rel.to_string_lossy()),
                kind: db::FileKind::Dir,
            });
        }
    }
    // Pass 2: regular files.
    for (rel, item) in &items {
        if matches!(item, StageItem::File) {
            let src = staging.join(rel);
            let dest = root.join(rel);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)
                    .with_context(|| format!("create_dir_all {}", parent.display()))?;
            }
            // fs::copy follows a destination symlink: a package must never
            // write through one into another package's file.
            if dest
                .symlink_metadata()
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false)
            {
                std::fs::remove_file(&dest)
                    .with_context(|| format!("replacing symlink {}", dest.display()))?;
            }
            // Write beside the target and rename over it: atomic, and a running executable (lang
            // itself, busybox, init) is replaced instead of failing with "text file busy". The temp
            // file is created exclusively (O_EXCL: it never follows a symlink someone planted there).
            let tmp = dest.with_file_name(format!(".{}.{}.lang-tmp", dest.file_name().unwrap().to_string_lossy(), std::process::id()));
            let _ = std::fs::remove_file(&tmp);
            {
                use std::os::unix::fs::OpenOptionsExt;
                let mut out = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)
                    .with_context(|| format!("create {}", tmp.display()))?;
                std::io::copy(&mut std::fs::File::open(&src)?, &mut out)
                    .with_context(|| format!("copy {} -> {}", src.display(), tmp.display()))?;
            }
            // the write cleared setuid/setgid and 0600 is not the final mode: reapply the source mode
            std::fs::set_permissions(&tmp, std::fs::metadata(&src)?.permissions())?;
            std::fs::rename(&tmp, &dest)
                .with_context(|| format!("install {}", dest.display()))?;
            files.push(db::FileEntry {
                path: format!("/{}", rel.to_string_lossy()),
                kind: db::FileKind::File {
                    sha256: fetch::sha256_file(&dest)?,
                },
            });
        }
    }
    // Pass 3: symlinks.
    for (rel, item) in &items {
        if let StageItem::Symlink(target) = item {
            let dest = root.join(rel);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)
                    .with_context(|| format!("create_dir_all {}", parent.display()))?;
            }
            let _ = std::fs::remove_file(&dest);
            std::os::unix::fs::symlink(target, &dest)
                .with_context(|| format!("symlink {} -> {}", dest.display(), target.display()))?;
            files.push(db::FileEntry {
                path: format!("/{}", rel.to_string_lossy()),
                kind: db::FileKind::Symlink {
                    target: target.to_string_lossy().into_owned(),
                },
            });
        }
    }
    Ok(files)
}

enum StageItem {
    Dir(std::fs::Permissions),
    File,
    Symlink(PathBuf),
}

fn collect_staging(dir: &Path, staging: &Path, items: &mut Vec<(PathBuf, StageItem)>) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let meta = std::fs::symlink_metadata(&path)?;
        let rel = path.strip_prefix(staging)?.to_path_buf();
        if meta.file_type().is_symlink() {
            items.push((rel, StageItem::Symlink(std::fs::read_link(&path)?)));
        } else if meta.is_dir() {
            items.push((rel.clone(), StageItem::Dir(meta.permissions())));
            collect_staging(&path, staging, items)?;
        } else if meta.is_file() {
            items.push((rel, StageItem::File));
        }
    }
    Ok(())
}

pub(crate) fn cmd_remove(root: &Path, name: &str, force: bool) -> Result<()> {
    let Some(pkg) = db::get(root, name)? else {
        bail!("package '{}' is not installed", name);
    };

    if !force {
        let mut blockers = Vec::new();
        for meta in db::list(root)? {
            if meta.name != name && meta.dependencies.iter().any(|d| d == name) {
                blockers.push(meta.name);
            }
        }
        if !blockers.is_empty() {
            bail!(
                "refusing to remove '{}': required by {}",
                name,
                blockers.join(", ")
            );
        }
    }

    // Files and symlinks first, then directories deepest-first (remove_dir
    // only removes empty dirs; leftovers owned by other packages are kept).
    let mut dirs: Vec<&str> = Vec::new();
    for file in &pkg.files {
        let path = root.join(file.path.trim_start_matches('/'));
        match file.kind {
            db::FileKind::Dir => {
                dirs.push(&file.path);
                continue;
            }
            _ => {
                if path.symlink_metadata().is_ok() {
                    std::fs::remove_file(&path)?;
                }
            }
        }
    }
    dirs.sort_by_key(|p| std::cmp::Reverse(p.matches('/').count()));
    for d in dirs {
        let _ = std::fs::remove_dir(root.join(d.trim_start_matches('/')));
    }
    db::remove_entry(root, name)?;
    apkdb::unregister(root, name)?;
    println!("removed {}", name);
    Ok(())
}

fn cmd_search(repo: &Path, term: &str) -> Result<()> {
    let term = term.to_lowercase();
    let mut found = 0;
    if repo.is_dir() {
        for entry in std::fs::read_dir(repo)? {
            let dir = entry?.path();
            let recipe_path = dir.join("recipe.toml");
            if !recipe_path.exists() {
                continue;
            }
            let recipe = recipe::Recipe::load(&recipe_path)?;
            let pkg = &recipe.package;
            if pkg.name.to_lowercase().contains(&term)
                || pkg.description.to_lowercase().contains(&term)
            {
                println!("{}-{}: {}", pkg.name, pkg.version, pkg.description);
                found += 1;
            }
        }
    }
    if found == 0 {
        println!("no packages matching '{}'", term);
    }
    Ok(())
}

fn cmd_info(root: &Path, repo: &Path, name: &str) -> Result<()> {
    let recipe_path = repo.join(name).join("recipe.toml");
    if recipe_path.exists() {
        let recipe = recipe::Recipe::load(&recipe_path)?;
        let pkg = &recipe.package;
        println!("name:        {}", pkg.name);
        println!("version:     {}", pkg.version);
        println!("description: {}", pkg.description);
        println!("license:     {}", pkg.license);
        if !recipe.features.flags.is_empty() {
            let names: Vec<_> = recipe
                .features
                .flags
                .keys()
                .map(|f| {
                    if recipe.features.default.contains(f) {
                        format!("{} (default)", f)
                    } else {
                        f.clone()
                    }
                })
                .collect();
            println!("features:    {}", names.join(", "));
        }
    }
    match db::get(root, name)? {
        Some(pkg) => {
            println!("status:      installed ({})", pkg.meta.reason);
            println!("features on: {}", pkg.meta.features.join(", "));
            println!("files:       {}", pkg.files.len());
            if !pkg.meta.dependencies.is_empty() {
                println!("depends on:  {}", pkg.meta.dependencies.join(", "));
            }
        }
        None => {
            if !recipe_path.exists() {
                bail!("unknown package '{}'", name);
            }
            println!("status:      not installed");
        }
    }
    Ok(())
}

fn cmd_list(root: &Path) -> Result<()> {
    let installed = db::list(root)?;
    if installed.is_empty() {
        println!("no packages installed");
        return Ok(());
    }
    for meta in installed {
        println!(
            "{}-{} [{}] features: {}",
            meta.name,
            meta.version,
            meta.reason,
            if meta.features.is_empty() {
                "-".to_string()
            } else {
                meta.features.join(",")
            }
        );
    }
    Ok(())
}

fn cmd_sync(repo: &Path) -> Result<()> {
    // Remote (git) sync is not implemented in this increment; the repo is a
    // local directory. Report what is available.
    let mut count = 0;
    if repo.is_dir() {
        for entry in std::fs::read_dir(repo)? {
            if entry?.path().join("recipe.toml").exists() {
                count += 1;
            }
        }
    }
    println!(
        "sync: remote repositories not implemented yet; using local repo {} ({} recipes)",
        repo.display(),
        count
    );
    Ok(())
}

fn cmd_verify(root: &Path, name: Option<&str>) -> Result<()> {
    let names: Vec<String> = match name {
        Some(n) => {
            if db::get(root, n)?.is_none() {
                bail!("package '{}' is not installed", n);
            }
            vec![n.to_string()]
        }
        None => db::list(root)?.into_iter().map(|m| m.name).collect(),
    };
    let mut problems = 0;
    for n in &names {
        let pkg = db::get(root, n)?.unwrap();
        for file in &pkg.files {
            let path = root.join(file.path.trim_start_matches('/'));
            match &file.kind {
                db::FileKind::Dir => {
                    if !path.is_dir() {
                        println!("MISSING  {}:{}", n, file.path);
                        problems += 1;
                    }
                }
                db::FileKind::File { sha256 } => {
                    if path.symlink_metadata().is_err() {
                        println!("MISSING  {}:{}", n, file.path);
                        problems += 1;
                    } else {
                        let actual = fetch::sha256_file(&path)
                            .with_context(|| format!("hashing {}", path.display()))?;
                        if &actual != sha256 {
                            println!("MODIFIED {}:{}", n, file.path);
                            problems += 1;
                        }
                    }
                }
                db::FileKind::Symlink { target } => match std::fs::read_link(&path) {
                    Ok(actual) if actual == Path::new(target) => {}
                    Ok(_) => {
                        println!("MODIFIED {}:{}", n, file.path);
                        problems += 1;
                    }
                    Err(_) => {
                        if path.symlink_metadata().is_ok() {
                            println!("MODIFIED {}:{} (not a symlink)", n, file.path);
                        } else {
                            println!("MISSING  {}:{}", n, file.path);
                        }
                        problems += 1;
                    }
                },
            }
        }
    }
    if problems == 0 {
        println!("verify: all files OK");
    } else {
        bail!("verify: {} problem(s) found", problems);
    }
    Ok(())
}

#[cfg(test)]
mod install_tests {
    use super::*;

    #[test]
    fn install_never_writes_through_a_planted_temp_symlink() {
        let base = std::env::temp_dir().join(format!("lang-inst-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (root, stage) = (base.join("root"), base.join("stage"));
        std::fs::create_dir_all(root.join("usr/bin")).unwrap();
        std::fs::create_dir_all(stage.join("usr/bin")).unwrap();
        std::fs::write(stage.join("usr/bin/tool"), "new").unwrap();
        // an attacker pre-creates the predictable temp names (pid-suffixed or not) as symlinks to a victim file
        let victim = base.join("victim");
        std::fs::write(&victim, "precious").unwrap();
        for n in [".tool.lang-tmp".to_string(), format!(".tool.{}.lang-tmp", std::process::id())] {
            std::os::unix::fs::symlink(&victim, root.join("usr/bin").join(n)).unwrap();
        }
        let files = install_staging(&root, &stage).unwrap();
        assert!(files.iter().any(|f| f.path == "/usr/bin/tool"));
        assert_eq!(std::fs::read_to_string(root.join("usr/bin/tool")).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "precious", "the planted symlink must not be followed");
    }
}
