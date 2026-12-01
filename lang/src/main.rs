mod apkdb;
mod binpkg;
mod builder;
mod clean;
mod config;
mod db;
mod doctor;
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
    /// Restore the installed versions of packages whose upgrades were interrupted
    Recover,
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

    let _lock = match &cli.command {
        Commands::Install { .. }
        | Commands::Remove { .. }
        | Commands::Clean { .. }
        | Commands::Depclean { yes: true }
        | Commands::Mark { .. }
        | Commands::Upgrade { check: false, .. }
        | Commands::Get { .. }
        | Commands::Rollback { .. }
        | Commands::Recover
        | Commands::Hold { .. } => Some(lock_file(root, "var/lib/lang/operation.lock")?),
        _ => None,
    };
    match &cli.command {
        Commands::Install { .. }
        | Commands::Remove { .. }
        | Commands::Depclean { yes: true }
        | Commands::Mark { .. }
        | Commands::Upgrade { check: false, .. }
        | Commands::Get { .. } => update::recover(root)?,
        _ => {}
    }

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
                let _lock = lock_file(root, "var/lib/lang/operation.lock")?;
                update::sync(root).map(|_| ())
            } else {
                if index::verify(root, &repo)? {
                    println!("sync: INDEX signature OK");
                }
                cmd_sync(&repo)
            }
        }
        Commands::Upgrade {
            names,
            only,
            except,
            security,
            all,
            check,
        } => update::upgrade(
            root,
            &update::Selection {
                names,
                only,
                except,
                security,
                all,
                check,
            },
        ),
        Commands::Get { names } => update::get(root, &names),
        Commands::Rollback { name } => update::rollback(root, &name),
        Commands::Recover => update::recover(root),
        Commands::Hold { name, release } => update::hold(root, &name, !release),
        Commands::Pack { name, out } => {
            let f = binpkg::pack(root, &name, &out)?;
            println!("{}", f.display());
            Ok(())
        }
        Commands::RepoIndex {
            dir,
            serial,
            expires_days,
            security,
        } => {
            print!(
                "{}",
                update::build_repo_index(&dir, serial, expires_days, &security)?
            );
            Ok(())
        }
        Commands::Image {
            action:
                ImageCmd::Build {
                    target,
                    out,
                    images,
                    user,
                    password_hash,
                    ssh_key,
                    hostname,
                    lang_bin,
                },
        } => {
            let images = images.unwrap_or_else(|| repo.join("../images"));
            let prov = image::Provision {
                user: user.as_deref(),
                password_hash: password_hash.as_deref(),
                ssh_key: ssh_key.as_deref(),
                hostname: hostname.as_deref(),
            };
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

fn lock_file(root: &Path, relative: &str) -> Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;

    std::fs::create_dir_all(root)?;
    ensure_parent_within_root(root, Path::new(relative))?;
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().context("lock path has no parent")?)?;
    if path.is_symlink() {
        bail!("refusing symlink lock {}", path.display());
    }
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&path)?;
    file.try_lock().with_context(|| {
        format!(
            "cannot lock {}; another package operation may be running",
            path.display()
        )
    })?;
    Ok(file)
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
            println!(
                "[{}/{}] {}-{} already installed, skipping",
                i + 1,
                total,
                pkg.name,
                pkg.version
            );
            continue;
        }
        if apkdb::load(root)?.names.contains(&pkg.name) {
            bail!(
                "{} is managed by apk; run `apk del {}` before `lang install`",
                pkg.name,
                pkg.name
            );
        }
        println!(
            "[{}/{}] installing {}-{}",
            i + 1,
            total,
            pkg.name,
            pkg.version
        );

        let (en, dis) = if is_target {
            (target_enable.clone(), target_disable.clone())
        } else {
            cfg.package_features(&pkg.name, &[], &[])
        };
        let resolved = features::resolve(&node.recipe, &en, &dis)?;

        let recipe_dir = node.path.parent().unwrap();
        let staging = builder::build(root, &node.recipe, recipe_dir, &resolved.flags, &build_env)?;
        let files = install_staging(root, &staging, None)?;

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
pub(crate) fn install_staging(
    root: &Path,
    staging: &Path,
    replacing: Option<&str>,
) -> Result<Vec<db::FileEntry>> {
    let mut items = Vec::new();
    collect_staging(staging, staging, &mut items)?;

    // Ownership conflicts are refused before the first write. Shared directory
    // paths are expected (merged usr); regular files and links have one owner.
    let apk = apkdb::load(root)?;
    for (rel, _) in &items {
        ensure_parent_within_root(root, rel)?;
    }
    let mut lang_owners = std::collections::HashMap::<String, String>::new();
    let mut replacing_files = std::collections::HashSet::<String>::new();
    for meta in db::list(root)? {
        if let Some(installed) = db::get(root, &meta.name)? {
            for f in installed.files {
                if !matches!(f.kind, db::FileKind::Dir) {
                    if replacing == Some(meta.name.as_str()) {
                        replacing_files.insert(f.path);
                    } else {
                        lang_owners.insert(f.path, meta.name.clone());
                    }
                }
            }
        }
    }
    for (rel, item) in &items {
        if matches!(item, StageItem::File | StageItem::Symlink(_)) {
            let abs = format!("/{}", rel.to_string_lossy());
            if let Some(owner) = apk.files.get(&abs) {
                bail!(
                    "/{} is owned by apk package {}; `apk del {}` first",
                    rel.to_string_lossy(),
                    owner,
                    owner
                );
            }
            if let Some(owner) = lang_owners.get(&abs) {
                bail!(
                    "{abs} is owned by lang package {owner}; remove or update that package first"
                );
            }
            let dest = root.join(rel);
            if std::fs::symlink_metadata(&dest).is_ok() && !replacing_files.contains(&abs) {
                bail!("refusing to overwrite unowned existing path {abs}");
            }
        }
    }

    // Back up every destination in a private directory. If any copy, rename or
    // manifest operation fails, restore the previous tree before returning.
    let backup_dir = binpkg::private_tmp_dir("lang-install-txn")?;
    let mut snapshots: Vec<(PathBuf, Snapshot)> = Vec::new();
    for (i, (rel, _)) in items.iter().enumerate() {
        let dest = root.join(rel);
        match std::fs::symlink_metadata(&dest) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                snapshots.push((dest, Snapshot::Absent))
            }
            Err(e) => {
                let _ = std::fs::remove_dir_all(&backup_dir);
                return Err(e.into());
            }
            Ok(m) if m.file_type().is_symlink() => match std::fs::read_link(&dest) {
                Ok(target) => snapshots.push((dest, Snapshot::Symlink(target))),
                Err(e) => {
                    let _ = std::fs::remove_dir_all(&backup_dir);
                    return Err(e.into());
                }
            },
            Ok(m) if m.is_dir() => snapshots.push((dest, Snapshot::Directory)),
            Ok(m) if m.is_file() => {
                let save = backup_dir.join(i.to_string());
                if let Err(e) = std::fs::copy(&dest, &save) {
                    let _ = std::fs::remove_dir_all(&backup_dir);
                    return Err(e.into());
                }
                snapshots.push((dest, Snapshot::File(save)));
            }
            Ok(_) => {
                let _ = std::fs::remove_dir_all(&backup_dir);
                bail!("refusing to replace special file {}", dest.display());
            }
        }
    }
    let result = install_staging_inner(root, staging, &items);
    let mut restore_failures = Vec::new();
    if result.is_err() {
        for (dest, prior) in snapshots.iter().rev() {
            match prior {
                Snapshot::Absent => {
                    let _ = std::fs::remove_file(dest);
                    let _ = std::fs::remove_dir(dest);
                }
                Snapshot::Directory => {}
                Snapshot::Symlink(target) => {
                    let _ = std::fs::remove_file(dest);
                    let _ = std::os::unix::fs::symlink(target, dest);
                }
                Snapshot::File(saved) => {
                    let tmp = dest.with_file_name(format!(".lang-restore-{}", std::process::id()));
                    let _ = std::fs::remove_file(&tmp);
                    let restored = (|| -> Result<()> {
                        use std::os::unix::fs::OpenOptionsExt;
                        let mut out = std::fs::OpenOptions::new()
                            .write(true)
                            .create_new(true)
                            .mode(0o600)
                            .open(&tmp)?;
                        std::io::copy(&mut std::fs::File::open(saved)?, &mut out)?;
                        std::fs::set_permissions(&tmp, std::fs::metadata(saved)?.permissions())?;
                        std::fs::rename(&tmp, dest)?;
                        Ok(())
                    })();
                    if let Err(e) = restored {
                        let _ = std::fs::remove_file(&tmp);
                        restore_failures.push(format!("{}: {e}", dest.display()));
                    }
                }
            }
        }
    }
    if !restore_failures.is_empty() {
        return result.with_context(|| {
            format!(
                "rollback could not restore {}; recovery files kept in {}",
                restore_failures.join(", "),
                backup_dir.display()
            )
        });
    }
    let _ = std::fs::remove_dir_all(&backup_dir);
    result
}

/// Reject a destination whose existing parent chain resolves outside the root.
/// This permits merged-/usr aliases such as `bin -> usr/bin` while preventing a
/// planted symlink from redirecting package writes into the host filesystem.
pub(crate) fn ensure_parent_within_root(root: &Path, relative: &Path) -> Result<()> {
    if relative
        .components()
        .any(|c| !matches!(c, std::path::Component::Normal(_)))
    {
        bail!("unsafe package path: {}", relative.display());
    }
    let canonical_root = std::fs::canonicalize(root)
        .with_context(|| format!("canonicalize install root {}", root.display()))?;
    let parent = relative.parent().unwrap_or_else(|| Path::new(""));
    let mut current = canonical_root.clone();
    for component in parent.components() {
        let std::path::Component::Normal(part) = component else {
            bail!("unsafe package path: {}", relative.display());
        };
        let next = current.join(part);
        match std::fs::symlink_metadata(&next) {
            Ok(_) => {
                let resolved = std::fs::canonicalize(&next)
                    .with_context(|| format!("resolve package destination {}", next.display()))?;
                if !resolved.starts_with(&canonical_root) {
                    bail!(
                        "package destination escapes install root through {}",
                        next.display()
                    );
                }
                if !resolved.is_dir() {
                    bail!(
                        "package destination parent is not a directory: {}",
                        next.display()
                    );
                }
                current = resolved;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => current = next,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

enum Snapshot {
    Absent,
    Directory,
    File(PathBuf),
    Symlink(PathBuf),
}

#[cfg(test)]
std::thread_local! {
    static FAIL_INSTALL_COPY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn install_staging_inner(
    root: &Path,
    staging: &Path,
    items: &[(PathBuf, StageItem)],
) -> Result<Vec<db::FileEntry>> {
    let mut files = Vec::new();
    // Pass 1: directories (with permissions, e.g. /tmp 1777). Skip if the
    // destination already exists (including as a symlink into the rootfs).
    for (rel, item) in items {
        if let StageItem::Dir(perms) = item {
            let dest = root.join(rel);
            let created = dest.symlink_metadata().is_err();
            if created {
                std::fs::create_dir_all(&dest)
                    .with_context(|| format!("create_dir_all {}", dest.display()))?;
                std::fs::set_permissions(&dest, perms.clone())?;
            } else if !dest.is_dir() {
                bail!(
                    "directory path collides with a non-directory: {}",
                    dest.display()
                );
            }
            files.push(db::FileEntry {
                path: format!("/{}", rel.to_string_lossy()),
                kind: db::FileKind::Dir,
            });
        }
    }
    // Pass 2: regular files.
    for (rel, item) in items {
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
            let tmp = dest.with_file_name(format!(
                ".{}.{}.lang-tmp",
                dest.file_name().unwrap().to_string_lossy(),
                std::process::id()
            ));
            let _ = std::fs::remove_file(&tmp);
            let copied = (|| -> Result<()> {
                use std::os::unix::fs::OpenOptionsExt;
                let mut out = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&tmp)
                    .with_context(|| format!("create {}", tmp.display()))?;
                std::io::copy(&mut std::fs::File::open(&src)?, &mut out)
                    .with_context(|| format!("copy {} -> {}", src.display(), tmp.display()))?;
                #[cfg(test)]
                if FAIL_INSTALL_COPY.replace(false) {
                    use std::io::Write;
                    std::fs::File::options()
                        .write(true)
                        .open("/dev/full")?
                        .write_all(b"test disk-full error")?;
                }
                // Reapply source mode after writing, including setuid/setgid bits.
                std::fs::set_permissions(&tmp, std::fs::metadata(&src)?.permissions())?;
                std::fs::rename(&tmp, &dest)
                    .with_context(|| format!("install {}", dest.display()))?;
                Ok(())
            })();
            if let Err(error) = copied {
                let _ = std::fs::remove_file(&tmp);
                return Err(error);
            }
            files.push(db::FileEntry {
                path: format!("/{}", rel.to_string_lossy()),
                kind: db::FileKind::File {
                    sha256: fetch::sha256_file(&dest)?,
                },
            });
        }
    }
    // Pass 3: symlinks.
    for (rel, item) in items {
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

fn collect_staging(
    dir: &Path,
    staging: &Path,
    items: &mut Vec<(PathBuf, StageItem)>,
) -> Result<()> {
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
                ensure_parent_within_root(root, Path::new(file.path.trim_start_matches('/')))?;
                if path.symlink_metadata().is_ok() {
                    std::fs::remove_file(&path)?;
                }
            }
        }
    }
    dirs.sort_by_key(|p| std::cmp::Reverse(p.matches('/').count()));
    for d in dirs {
        let rel = Path::new(d.trim_start_matches('/'));
        ensure_parent_within_root(root, rel)?;
        let _ = std::fs::remove_dir(root.join(rel));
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
            let relative = Path::new(file.path.trim_start_matches('/'));
            ensure_parent_within_root(root, relative)?;
            let path = root.join(relative);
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
        for n in [
            ".tool.lang-tmp".to_string(),
            format!(".tool.{}.lang-tmp", std::process::id()),
        ] {
            std::os::unix::fs::symlink(&victim, root.join("usr/bin").join(n)).unwrap();
        }
        let files = install_staging(&root, &stage, None).unwrap();
        assert!(files.iter().any(|f| f.path == "/usr/bin/tool"));
        assert_eq!(
            std::fs::read_to_string(root.join("usr/bin/tool")).unwrap(),
            "new"
        );
        assert_eq!(
            std::fs::read_to_string(&victim).unwrap(),
            "precious",
            "the planted symlink must not be followed"
        );
    }

    #[test]
    fn install_refuses_to_replace_an_unowned_file() {
        let base = std::env::temp_dir().join(format!("lang-collision-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (root, stage) = (base.join("root"), base.join("stage"));
        std::fs::create_dir_all(root.join("usr/bin")).unwrap();
        std::fs::create_dir_all(stage.join("usr/bin")).unwrap();
        std::fs::write(root.join("usr/bin/tool"), "user data").unwrap();
        std::fs::write(stage.join("usr/bin/tool"), "package data").unwrap();
        let err = install_staging(&root, &stage, None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("unowned existing path"), "{err}");
        assert_eq!(
            std::fs::read_to_string(root.join("usr/bin/tool")).unwrap(),
            "user data"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn install_removes_partial_output_after_enospc() {
        let root = binpkg::tests::demo_root("txn-enospc", "1.0");
        let stage = binpkg::private_tmp_dir("lang-enospc-stage").unwrap();
        std::fs::create_dir_all(stage.join("usr/bin")).unwrap();
        std::fs::write(stage.join("usr/bin/demo"), "binary 2.0").unwrap();
        FAIL_INSTALL_COPY.set(true);
        let err = install_staging(&root, &stage, Some("demo")).unwrap_err();
        assert_eq!(
            err.downcast_ref::<std::io::Error>().unwrap().kind(),
            std::io::ErrorKind::StorageFull
        );
        assert_eq!(
            std::fs::read(root.join("usr/bin/demo")).unwrap(),
            b"binary 1.0"
        );
        assert_eq!(std::fs::read_dir(root.join("usr/bin")).unwrap().count(), 2);
        assert_eq!(db::get(&root, "demo").unwrap().unwrap().meta.version, "1.0");
        std::fs::remove_dir_all(stage).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn install_restores_previous_files_after_a_late_filesystem_failure() {
        let root = binpkg::tests::demo_root("txn-rollback", "1.0");
        let stage = std::env::temp_dir().join(format!("lang-txn-stage-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&stage);
        std::fs::create_dir_all(stage.join("usr/bin")).unwrap();
        std::fs::write(stage.join("usr/bin/demo"), "binary 2.0").unwrap();
        std::os::unix::fs::symlink("new-target", stage.join("usr/bin/blocked")).unwrap();

        // The installed manifest owns this path as a symlink, but the filesystem
        // has a directory there. The regular-file pass succeeds before the later
        // symlink pass fails, exercising restoration after partial installation.
        let blocked = root.join("usr/bin/blocked");
        std::fs::create_dir(&blocked).unwrap();
        std::fs::write(blocked.join("keep"), "preserve").unwrap();
        let installed = db::get(&root, "demo").unwrap().unwrap();
        let mut files = installed.files;
        files.push(db::FileEntry {
            path: "/usr/bin/blocked".into(),
            kind: db::FileKind::Symlink {
                target: "old-target".into(),
            },
        });
        db::record_install(
            &root,
            &db::pkg_dir(&root, "demo").join("recipe.toml"),
            &installed.meta,
            &files,
        )
        .unwrap();

        let err = install_staging(&root, &stage, Some("demo")).unwrap_err();
        assert!(err.to_string().contains("symlink"), "{err}");
        assert_eq!(
            std::fs::read_to_string(root.join("usr/bin/demo")).unwrap(),
            "binary 1.0",
            "the earlier successful replacement must be rolled back"
        );
        assert_eq!(
            std::fs::read_to_string(blocked.join("keep")).unwrap(),
            "preserve",
            "the conflicting directory must remain intact"
        );
        let _ = std::fs::remove_dir_all(&stage);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn install_refuses_a_parent_symlink_that_escapes_the_root() {
        let base = std::env::temp_dir().join(format!("lang-parent-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (root, stage, outside) = (base.join("root"), base.join("stage"), base.join("outside"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(stage.join("escape")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(stage.join("escape/probe"), "must not escape").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("escape")).unwrap();

        assert!(install_staging(&root, &stage, None).is_err());
        assert!(!outside.join("probe").exists());
        std::fs::remove_dir_all(&base).unwrap();
    }
}
