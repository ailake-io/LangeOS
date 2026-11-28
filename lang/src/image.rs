//! `lang image build` (spec §5.4): assembles a rootfs from the file lists of the
//! installed packages named in <images>/<target>.toml, then packs it. Fails when
//! the result exceeds the target's `max_mb` (size regressions are build errors).

use crate::db::{self, FileKind};
use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Deserialize)]
struct Manifest {
    packages: Vec<String>,
    max_mb: u64,
    /// Output format when it differs from the target name (e.g. target "desktop" = "qcow2").
    kind: Option<String>,
    /// Binary Alpine packages added with the root's static apk (needs network on the host).
    #[serde(default)]
    apk: Vec<String>,
    /// qcow2/raw disk size in MB (default 1024).
    disk_mb: Option<u64>,
    /// Target CPU architecture of the Alpine binaries in `apk` (default: the root's own). For
    /// "aarch64" the lang packages are only the architecture-independent ones; `lang` itself is
    /// supplied with --lang-bin and the applet links are created through qemu-aarch64.
    arch: Option<String>,
    /// Other manifests whose `apk` and `services` are merged into this one (e.g. "basics").
    #[serde(default)]
    include: Vec<String>,
    /// Edition manifests whose package lists are embedded in the image (for lange-install).
    #[serde(default)]
    editions: Vec<String>,
    /// lang packages (from the binary repository) an edition adds to a minimal system, e.g. the
    /// graphical kernel and the desktop session. Embedded for `lange-stack install EDITION`.
    #[serde(default)]
    lang_packages: Vec<String>,
    /// The edition lange-install proposes by default on this ISO (one ISO per kind of system: server, desktop, gaming).
    default_edition: Option<String>,
    /// OpenRC services to enable, as "<runlevel>:<service>" (e.g. "default:dropbear").
    #[serde(default)]
    services: Vec<String>,
    /// Paths (relative to the image root) removed from the finished tree: a directory, a file, or
    /// "dir/*.ext" / "dir/prefix*" (one `*`, last component only). Keeps development files out of runtime images.
    #[serde(default)]
    prune: Vec<String>,
}

/// Remove `prune` entries from the staged tree (never outside it).
fn prune_tree(root: &Path, pats: &[String]) -> Result<()> {
    for pat in pats {
        ensure!(
            !pat.starts_with('/') && !pat.split('/').any(|c| c == ".."),
            "prune pattern '{pat}' must be a relative path without '..'"
        );
        let (dir, last) = pat.rsplit_once('/').unwrap_or(("", pat.as_str()));
        let d = root.join(dir);
        if let Some((pre, suf)) = last.split_once('*') {
            let Ok(rd) = std::fs::read_dir(&d) else {
                continue;
            };
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                if n.len() >= pre.len() + suf.len() && n.starts_with(pre) && n.ends_with(suf) {
                    let p = e.path();
                    if p.is_dir() && !p.is_symlink() {
                        std::fs::remove_dir_all(&p)?
                    } else {
                        std::fs::remove_file(&p)?
                    }
                }
            }
        } else {
            let p = d.join(last);
            match std::fs::symlink_metadata(&p) {
                Ok(m) if m.is_dir() => std::fs::remove_dir_all(&p)?,
                Ok(_) => std::fs::remove_file(&p)?,
                Err(_) => {}
            }
        }
    }
    Ok(())
}

fn dir_size(p: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(p) else {
        return 0;
    };
    rd.flatten()
        .map(|e| match e.metadata() {
            Ok(m) if m.is_dir() => dir_size(&e.path()),
            Ok(m) => m.len(),
            _ => 0,
        })
        .sum()
}

fn stage(root: &Path, pkgs: &[String], dest: &Path) -> Result<()> {
    for name in pkgs {
        let pkg = db::get(root, name)?
            .with_context(|| format!("package '{name}' is not installed in {}", root.display()))?;
        // the installed system must know what it has, or `lang upgrade`/`depclean` would see nothing
        db::copy_entry(root, dest, name)?;
        for f in &pkg.files {
            let rel = f.path.trim_start_matches('/');
            let to = dest.join(rel);
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent)?;
            }
            match &f.kind {
                FileKind::Dir => {
                    if to.symlink_metadata().is_err() {
                        std::fs::create_dir_all(&to)?;
                    }
                    // keep the source directory's mode (/tmp 1777, /root 0700), not the build umask's
                    if let Ok(m) = std::fs::metadata(root.join(rel)) {
                        if to.is_dir() && !to.symlink_metadata()?.file_type().is_symlink() {
                            std::fs::set_permissions(&to, m.permissions())?;
                        }
                    }
                }
                FileKind::File { .. } => {
                    std::fs::copy(root.join(rel), &to)
                        .with_context(|| format!("copy {}", f.path))?;
                    // the write cleared setuid/setgid (e.g. doas): reapply the source mode
                    std::fs::set_permissions(
                        &to,
                        std::fs::metadata(root.join(rel))?.permissions(),
                    )?;
                }
                FileKind::Symlink { target } => {
                    let _ = std::fs::remove_file(&to);
                    std::os::unix::fs::symlink(target, &to)?;
                }
            }
        }
    }
    Ok(())
}

/// Fresh apk db + world holding only the virtual `lang-<pkg>` stanzas of the staged packages,
/// so apk never reinstalls what lang provides and never sees packages missing from the image.
fn reset_apk_db(root: &Path, stage: &Path, pkgs: &[String]) -> Result<()> {
    for f in ["lib/apk/db/installed", "etc/apk/world"] {
        if stage.join(f).exists() {
            std::fs::write(stage.join(f), "")?;
        }
    }
    for name in pkgs {
        let recipe = crate::recipe::Recipe::load(&db::pkg_dir(root, name).join("recipe.toml"))?;
        let p = &recipe.package;
        crate::apkdb::register(stage, &p.name, &p.version, &p.apk_provides)?;
    }
    Ok(())
}

/// Runs the root's static apk against the staged rootfs inside a user namespace: the caller is
/// root, and the subuid/subgid range covers the other owners apk chowns to (e.g. root:messagebus).
/// Package scripts run chrooted into the stage by apk itself.
fn apk_add(root: &Path, stage: &Path, pkgs: &[String], arch: Option<&str>) -> Result<()> {
    if let Some(a) = arch {
        std::fs::write(stage.join("etc/apk/arch"), format!("{a}\n"))?;
        // each architecture's index is signed with its own keys (alpine-keys ships them per arch)
        let kdir = stage.join("usr/share/apk/keys").join(a);
        if let Ok(rd) = std::fs::read_dir(&kdir) {
            for e in rd.flatten() {
                std::fs::copy(e.path(), stage.join("etc/apk/keys").join(e.file_name()))?;
            }
        }
        let repos = stage.join("etc/apk/repositories");
        if !repos.exists() {
            std::fs::write(repos, "https://dl-cdn.alpinelinux.org/alpine/v3.22/main\nhttps://dl-cdn.alpinelinux.org/alpine/v3.22/community\n")?;
        }
    }
    for args in [
        vec!["update"],
        [
            vec!["add"],
            if arch.is_some() {
                vec!["--no-scripts"]
            } else {
                vec![]
            },
            pkgs.iter().map(String::as_str).collect(),
        ]
        .concat(),
    ] {
        let ok = Command::new("unshare")
            .args(["--user", "--map-root-user", "--map-auto"])
            .arg(root.join("usr/bin/apk"))
            .arg("--root")
            .arg(stage)
            .args(arch.map(|a| vec!["--arch", a]).unwrap_or_default())
            .arg("--no-cache")
            .args(&args)
            .status()?;
        if !ok.success() {
            bail!("apk {} failed", args.join(" "));
        }
    }
    Ok(())
}

/// True when the symlink, resolved inside `stage` with /bin and /sbin folded into usr/bin
/// (our merged-usr layout), points back at itself.
fn points_to_itself(stage: &Path, link: &Path) -> bool {
    let Ok(t) = std::fs::read_link(link) else {
        return false;
    };
    let abs = if t.is_absolute() {
        stage.join(t.strip_prefix("/").unwrap())
    } else {
        link.parent().unwrap().join(t)
    };
    let mut norm = PathBuf::new();
    for c in abs.components() {
        match c {
            std::path::Component::ParentDir => {
                norm.pop();
            }
            c => norm.push(c),
        }
    }
    let fold = |p: &Path| match p.strip_prefix(stage) {
        Ok(r) if r.starts_with("bin") || r.starts_with("sbin") => stage
            .join("usr/bin")
            .join(r.components().skip(1).collect::<PathBuf>()),
        _ => p.to_path_buf(),
    };
    fold(&norm) == fold(link)
}

fn symlink_loops(stage: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        match e.file_type() {
            // a link to a directory (bin -> usr/bin) is the merged-usr layout itself, not a loop
            Ok(t)
                if t.is_symlink()
                    && !std::fs::metadata(&p).map(|m| m.is_dir()).unwrap_or(false)
                    && points_to_itself(stage, &p) =>
            {
                out.push(p)
            }
            Ok(t) if t.is_dir() => symlink_loops(stage, &p, out),
            _ => {}
        }
    }
}

/// A fresh 0700 directory under the temp dir. `create_dir` fails on an existing path, so a name
/// pre-created (or symlinked) by another user in a shared /tmp can never be reused.
fn private_work_dir() -> Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    for attempt in 0..100u32 {
        let dir = std::env::temp_dir().join(format!(
            "lang-image-{}-{}-{}",
            std::process::id(),
            nanos,
            attempt
        ));
        match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    bail!("cannot create a private work directory")
}

/// Our rootfs is merged-usr (/sbin -> usr/bin) but Alpine packages ship e.g. /sbin/udevadm (file)
/// plus /usr/bin/udevadm (symlink back to it): extracting both leaves a self-referencing link.
/// Restore the real file from the owning package's .apk.
fn fix_symlink_loops(root: &Path, stage: &Path, work: &Path) -> Result<()> {
    let mut loops = Vec::new();
    symlink_loops(stage, stage, &mut loops);
    if loops.is_empty() {
        return Ok(());
    }
    let owners = crate::apkdb::load(stage)?.files;
    for link in loops {
        let rel = format!("/{}", link.strip_prefix(stage)?.to_string_lossy());
        // apk records /bin/x or /sbin/x for what we see as /usr/bin/x (merged-usr)
        let base = link.file_name().unwrap().to_string_lossy();
        let pkg = [
            rel.clone(),
            format!("/bin/{base}"),
            format!("/sbin/{base}"),
            format!("/usr/sbin/{base}"),
        ]
        .iter()
        .find_map(|k| owners.get(k))
        .with_context(|| format!("{rel} is a symlink loop with no apk owner"))?;
        let dl = work.join("fetch");
        std::fs::create_dir_all(&dl)?;
        let ok = Command::new("unshare")
            .args(["--user", "--map-root-user"])
            .arg(root.join("usr/bin/apk"))
            .arg("--root")
            .arg(stage)
            .args(["--no-cache", "fetch", "-o"])
            .arg(&dl)
            .arg(pkg)
            .status()?;
        if !ok.success() {
            bail!("apk fetch {pkg} failed");
        }
        let ex = work.join(format!("ex-{pkg}"));
        std::fs::create_dir_all(&ex)?;
        let apk = std::fs::read_dir(&dl)?
            .flatten()
            .map(|e| e.path())
            .find(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with(&format!("{pkg}-")))
            })
            .context("fetched .apk not found")?;
        Command::new("tar")
            .arg("-xzif")
            .arg(&apk)
            .arg("-C")
            .arg(&ex)
            .stderr(std::process::Stdio::null())
            .status()?;
        let name = link.file_name().unwrap();
        let real = ["sbin", "bin", "usr/sbin", "lib", "usr/lib"]
            .iter()
            .map(|d| ex.join(d).join(name))
            .find(|p| p.is_file() && !p.is_symlink())
            .with_context(|| format!("real file for {rel} not found in {pkg}"))?;
        std::fs::remove_file(&link)?;
        std::fs::copy(&real, &link)?;
        println!("  fixed symlink loop {rel} (from {pkg})");
    }
    // nothing may be left self-referencing: fail the build instead of shipping a broken file
    let mut left = Vec::new();
    symlink_loops(stage, stage, &mut left);
    anyhow::ensure!(
        left.is_empty(),
        "symlink loops remain after the fix: {left:?}"
    );
    Ok(())
}

/// A foreign-architecture busybox cannot create its own applet links (its post-install script
/// cannot run here), so list the applets with qemu-user and link them to /bin/busybox.
fn link_busybox_applets(stage: &Path, qemu: &str) -> Result<()> {
    let out = Command::new(qemu)
        .arg("-L")
        .arg(stage)
        .arg(stage.join("usr/bin/busybox"))
        .arg("--list-full")
        .output()
        .with_context(|| format!("running {qemu} (qemu-user) for the busybox applet list"))?;
    anyhow::ensure!(
        out.status.success(),
        "busybox --list-full failed under {qemu}"
    );
    for rel in String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.is_empty())
    {
        let dest = stage.join(rel);
        if dest.symlink_metadata().is_ok() {
            continue;
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::os::unix::fs::symlink("/bin/busybox", dest)?;
    }
    Ok(())
}

/// Deletes the work directory when dropped. The stage holds subuid-owned files, so it is removed from
/// inside the user namespace that owns them (a plain remove_dir_all would leave them behind).
struct WorkGuard(PathBuf);
impl Drop for WorkGuard {
    fn drop(&mut self) {
        let _ = in_userns().args(["rm", "-rf"]).arg(&self.0).status();
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `unshare --user --map-root-user --map-auto`: the namespace apk ran in. Files it created with other
/// owners (chrony, messagebus…) belong to subuids of this user: only inside the namespace can they be
/// read, packed with their real ownership, and deleted.
fn in_userns() -> Command {
    let mut c = Command::new("unshare");
    c.args(["--user", "--map-root-user", "--map-auto"]);
    c
}

fn enable_services(stage: &Path, services: &[String]) -> Result<()> {
    for sv in services {
        let (level, name) = sv
            .split_once(':')
            .with_context(|| format!("service '{sv}' must be <runlevel>:<name>"))?;
        let dir = stage.join("etc/runlevels").join(level);
        std::fs::create_dir_all(&dir)?;
        let link = dir.join(name);
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(format!("/etc/init.d/{name}"), link)?;
    }
    Ok(())
}

fn load_manifest(images: &Path, name: &str) -> Result<Manifest> {
    let path = images.join(format!("{name}.toml"));
    toml::from_str(
        &std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?,
    )
    .with_context(|| format!("parsing {}", path.display()))
}

/// The manifest with its `include`d manifests' apk packages and services merged in (order kept,
/// duplicates dropped).
fn merged(images: &Path, name: &str) -> Result<Manifest> {
    let mut m = load_manifest(images, name)?;
    for inc in m.include.clone() {
        let i = load_manifest(images, &inc)?;
        m.apk.extend(i.apk);
        m.services.extend(i.services);
    }
    let mut seen = std::collections::HashSet::new();
    m.apk.retain(|p| seen.insert(p.clone()));
    let mut seen = std::collections::HashSet::new();
    m.services.retain(|p| seen.insert(p.clone()));
    Ok(m)
}

/// Write each edition's package and service lists where lange-install finds them.
fn embed_editions(
    images: &Path,
    stage: &Path,
    editions: &[String],
    default: Option<&str>,
) -> Result<()> {
    let dir = stage.join("usr/share/lange/editions");
    for ed in editions {
        let em = merged(images, ed)?;
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join(format!("{ed}.apk")), em.apk.join("\n") + "\n")?;
        std::fs::write(
            dir.join(format!("{ed}.services")),
            em.services.join("\n") + "\n",
        )?;
        std::fs::write(
            dir.join(format!("{ed}.lang")),
            em.lang_packages.join("\n")
                + if em.lang_packages.is_empty() {
                    ""
                } else {
                    "\n"
                },
        )?;
    }
    if let Some(d) = default {
        ensure!(
            editions.iter().any(|e| e == d),
            "default_edition '{d}' is not one of the editions of this image"
        );
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("default"), format!("{d}\n"))?;
    }
    Ok(())
}

/// Non-interactive provisioning (skips the first-boot wizard): account, groups, hostname, SSH key.
/// root stays locked. Ownership of /home is fixed by mkimage.sh through the .lange-chown list.
pub struct Provision<'a> {
    pub user: Option<&'a str>,
    pub password_hash: Option<&'a str>,
    pub ssh_key: Option<&'a Path>,
    pub hostname: Option<&'a str>,
}

fn replace_group_member(group_file: &str, group: &str, user: &str) -> String {
    group_file
        .lines()
        .map(|l| {
            if l.starts_with(&format!("{group}:")) {
                let sep = if l.ends_with(':') { "" } else { "," };
                format!("{l}{sep}{user}")
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

fn provision(stage: &Path, p: &Provision) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let key = match p.ssh_key {
        Some(f) => {
            let k =
                std::fs::read_to_string(f).with_context(|| format!("reading {}", f.display()))?;
            anyhow::ensure!(
                ["ssh-", "ecdsa-", "sk-"]
                    .iter()
                    .any(|x| k.trim_start().starts_with(x)),
                "{} is not an SSH public key",
                f.display()
            );
            Some(k.trim_end().to_string() + "\n")
        }
        None => None,
    };
    if let Some(h) = p.hostname {
        anyhow::ensure!(
            !h.is_empty() && h.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'),
            "invalid hostname '{h}'"
        );
        std::fs::write(stage.join("etc/hostname"), format!("{h}\n"))?;
    }
    let mut chown = String::new();
    // the key goes to the new user, or to root when there is no user (key-only root, cloud style)
    let (key_home, key_owner): (String, (u32, u32)) = match p.user {
        Some(u) => {
            anyhow::ensure!(
                u != "root"
                    && !u.is_empty()
                    && u.chars().all(|c| c.is_ascii_lowercase()
                        || c.is_ascii_digit()
                        || c == '-'
                        || c == '_')
                    && !u.starts_with(|c: char| c.is_ascii_digit() || c == '-'),
                "invalid user name '{u}'"
            );
            let hash = p
                .password_hash
                .context("--user needs --password-hash (e.g. from `mkpasswd -m sha512`)")?;
            anyhow::ensure!(
                hash.starts_with("$6$") || hash.starts_with("$5$") || hash.starts_with("$y$"),
                "--password-hash must be a crypt(3) sha256/sha512/yescrypt hash"
            );
            let append = |f: &str, line: String| -> Result<()> {
                let path = stage.join(f);
                let old = std::fs::read_to_string(&path)?;
                std::fs::write(&path, old.trim_end().to_string() + "\n" + &line + "\n")?;
                Ok(())
            };
            append(
                "etc/passwd",
                format!("{u}:x:1000:1000:{u}:/home/{u}:/bin/sh"),
            )?;
            append("etc/shadow", format!("{u}:{hash}:19000:0:99999:7:::"))?;
            append("etc/group", format!("{u}:x:1000:"))?;
            let gp = stage.join("etc/group");
            let mut g = std::fs::read_to_string(&gp)?;
            for grp in ["wheel", "audio", "video", "input", "seat"] {
                g = replace_group_member(&g, grp, u);
            }
            std::fs::write(&gp, g)?;
            // subordinate id ranges so rootless containers work for the provisioned user
            std::fs::write(stage.join("etc/subuid"), format!("{u}:100000:65536\n"))?;
            std::fs::write(stage.join("etc/subgid"), format!("{u}:100000:65536\n"))?;
            let home = stage.join("home").join(u);
            std::fs::create_dir_all(&home)?;
            std::fs::set_permissions(&home, std::fs::Permissions::from_mode(0o700))?;
            std::fs::write(stage.join("etc/lange-setup.done"), "")?; // provisioned: no wizard
            chown.push_str(&format!("1000 1000 home/{u}\n"));
            (format!("home/{u}"), (1000, 1000))
        }
        None => ("root".to_string(), (0, 0)),
    };
    if let Some(k) = &key {
        let ssh = stage.join(&key_home).join(".ssh");
        std::fs::create_dir_all(&ssh)?;
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o700))?;
        std::fs::write(ssh.join("authorized_keys"), k)?;
        std::fs::set_permissions(
            ssh.join("authorized_keys"),
            std::fs::Permissions::from_mode(0o600),
        )?;
        if key_owner.0 != 0 {
            chown.push_str(&format!(
                "{} {} {}/.ssh\n",
                key_owner.0, key_owner.1, key_home
            ));
        }
    }
    // dropbear: never root with a password; no passwords at all when a key was provisioned
    if stage.join("etc/init.d/dropbear").exists() {
        std::fs::create_dir_all(stage.join("etc/conf.d"))?;
        let opts = match (&key, p.user) {
            (Some(_), _) => {
                if p.user.is_some() {
                    "-s -w"
                } else {
                    "-s"
                }
            }
            (None, _) => "-w",
        };
        std::fs::write(
            stage.join("etc/conf.d/dropbear"),
            format!("DROPBEAR_OPTS=\"{opts}\"\n"),
        )?;
    }
    if !chown.is_empty() {
        std::fs::write(stage.join(".lange-chown"), chown)?;
    }
    Ok(())
}

/// Pack `dir` keeping each entry's exact mode (shadow 0600, doas setuid, /root 0700) but owned by
/// root:root instead of the build user. (tar's Deterministic mode would flatten modes to 0644/0755.)
fn append_tree<W: std::io::Write>(b: &mut tar::Builder<W>, dir: &Path, rel: &Path) -> Result<()> {
    let mut names: Vec<_> = std::fs::read_dir(dir.join(rel))?.collect::<std::io::Result<_>>()?;
    names.sort_by_key(|e| e.file_name());
    for e in names {
        let r = rel.join(e.file_name());
        let meta = std::fs::symlink_metadata(e.path())?;
        let mut h = tar::Header::new_gnu();
        h.set_metadata_in_mode(&meta, tar::HeaderMode::Complete);
        h.set_uid(0);
        h.set_gid(0);
        if meta.file_type().is_symlink() {
            b.append_link(&mut h, &r, std::fs::read_link(e.path())?)?;
        } else if meta.is_dir() {
            b.append_data(&mut h, &r, std::io::empty())?;
            append_tree(b, dir, &r)?;
        } else {
            b.append_data(&mut h, &r, std::fs::File::open(e.path())?)?;
        }
    }
    Ok(())
}

pub fn build(
    root: &Path,
    images: &Path,
    target: &str,
    out: Option<PathBuf>,
    prov: &Provision,
    lang_bin: Option<&Path>,
) -> Result<()> {
    let m = merged(images, target)?;
    let work = private_work_dir()?;
    let _cleanup = WorkGuard(work.clone()); // removed on every exit path, errors included
    let stage_dir = work.join("rootfs");
    stage(root, &m.packages, &stage_dir)?;
    reset_apk_db(root, &stage_dir, &m.packages)?;
    if !m.apk.is_empty() {
        apk_add(root, &stage_dir, &m.apk, m.arch.as_deref())?;
        if m.arch.is_some() {
            link_busybox_applets(&stage_dir, "qemu-aarch64")?;
        } else {
            fix_symlink_loops(root, &stage_dir, &work)?;
        }
    }
    if m.arch.is_some() {
        let lb = lang_bin.context(
            "this target needs --lang-bin (the cross-compiled lang for the target architecture)",
        )?;
        std::fs::copy(lb, stage_dir.join("usr/bin/lang"))?;
        std::fs::set_permissions(
            stage_dir.join("usr/bin/lang"),
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )?;
    }
    embed_editions(
        images,
        &stage_dir,
        &m.editions,
        m.default_edition.as_deref(),
    )?;
    enable_services(&stage_dir, &m.services)?;
    provision(&stage_dir, prov)?;
    prune_tree(&stage_dir, &m.prune)?;
    let kind = m.kind.as_deref().unwrap_or(target);
    let out = out.unwrap_or_else(|| {
        PathBuf::from(format!(
            "langeos-{target}.{}",
            match kind {
                "qcow2" => "qcow2",
                "iso" => "iso",
                "rpi" => "img",
                _ => "tar",
            }
        ))
    });

    let size = match kind {
        "docker" | "wsl" => {
            let size = dir_size(&stage_dir);
            let mut b = tar::Builder::new(std::fs::File::create(&out)?);
            append_tree(&mut b, &stage_dir, Path::new(""))?;
            b.finish()?;
            size
        }
        "qcow2" => {
            let raw = work.join("disk.raw");
            let ok = in_userns()
                .arg("sh")
                .arg(images.join("mkimage.sh"))
                .arg(&stage_dir)
                .arg(&raw)
                .arg(m.disk_mb.unwrap_or(1024).to_string())
                .status()?;
            if !ok.success() {
                bail!("mkimage.sh failed");
            }
            let ok = Command::new("qemu-img")
                .args(["convert", "-c", "-O", "qcow2"])
                .arg(&raw)
                .arg(&out)
                .status()?;
            if !ok.success() {
                bail!("qemu-img convert failed");
            }
            std::fs::metadata(&out)?.len()
        }
        "rpi" => {
            let ok = in_userns()
                .arg("sh")
                .arg(images.join("mkimage-rpi.sh"))
                .arg(&stage_dir)
                .arg(&out)
                .arg(m.disk_mb.unwrap_or(2048).to_string())
                .status()?;
            if !ok.success() {
                bail!("mkimage-rpi.sh failed");
            }
            // report the used size, not the sparse file's length
            dir_size(&stage_dir)
        }
        "iso" => {
            let ok = in_userns()
                .arg("sh")
                .arg(images.join("mkiso.sh"))
                .arg(&stage_dir)
                .arg(&out)
                .status()?;
            if !ok.success() {
                bail!("mkiso.sh failed");
            }
            std::fs::metadata(&out)?.len()
        }
        _ => bail!("unknown image kind '{kind}' (docker, wsl, qcow2, iso, rpi)"),
    };
    let limit = u128::from(m.max_mb) * 1024 * 1024;
    println!("{}: {} bytes (limit {} MiB)", out.display(), size, m.max_mb);
    if u128::from(size) > limit {
        std::fs::remove_file(&out).ok();
        bail!(
            "{target} image is {size} bytes, over the {} MiB limit",
            m.max_mb
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn prune_removes_dev_files_only_inside_the_tree() {
        let d = std::env::temp_dir().join(format!("lang-prune-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("usr/lib")).unwrap();
        std::fs::create_dir_all(d.join("usr/include/sys")).unwrap();
        std::fs::write(d.join("usr/lib/libc.a"), "a").unwrap();
        std::fs::write(d.join("usr/lib/libc.so"), "so").unwrap();
        std::fs::write(d.join("usr/include/sys/x.h"), "h").unwrap();
        prune_tree(
            &d,
            &[
                "usr/include".into(),
                "usr/lib/*.a".into(),
                "usr/missing".into(),
            ],
        )
        .unwrap();
        assert!(!d.join("usr/include").exists() && !d.join("usr/lib/libc.a").exists());
        assert!(
            d.join("usr/lib/libc.so").exists(),
            "only the matching extension goes"
        );
        assert!(
            prune_tree(&d, &["../etc".into()]).is_err()
                && prune_tree(&d, &["/etc".into()]).is_err()
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lang-img-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn stage_with_accounts(tag: &str) -> PathBuf {
        let s = tmp(tag);
        std::fs::create_dir_all(s.join("etc")).unwrap();
        std::fs::write(s.join("etc/passwd"), "root:x:0:0:root:/root:/bin/sh\n").unwrap();
        std::fs::write(s.join("etc/shadow"), "root:!:19000:0:99999:7:::\n").unwrap();
        std::fs::write(s.join("etc/group"), "root:x:0:\nwheel:x:10:\nvideo:x:12:\n").unwrap();
        std::fs::write(s.join("etc/hostname"), "langeos\n").unwrap();
        s
    }

    fn prov<'a>(
        user: Option<&'a str>,
        hash: Option<&'a str>,
        host: Option<&'a str>,
    ) -> Provision<'a> {
        Provision {
            user,
            password_hash: hash,
            ssh_key: None,
            hostname: host,
        }
    }

    #[test]
    fn provisioning_creates_the_account_and_locks_nothing_else() {
        let s = stage_with_accounts("prov");
        provision(
            &s,
            &prov(Some("alice"), Some("$6$salt$hash"), Some("srv01")),
        )
        .unwrap();
        let rd = |f: &str| std::fs::read_to_string(s.join(f)).unwrap();
        assert!(rd("etc/passwd").contains("alice:x:1000:1000:alice:/home/alice:/bin/sh"));
        assert!(rd("etc/shadow").contains("alice:$6$salt$hash:"));
        assert!(
            rd("etc/shadow").contains("root:!:"),
            "root must stay locked"
        );
        assert!(rd("etc/group").contains("wheel:x:10:alice"));
        assert!(rd("etc/group").contains("video:x:12:alice"));
        assert_eq!(rd("etc/hostname"), "srv01\n");
        assert!(
            s.join("etc/lange-setup.done").exists(),
            "provisioned systems skip the wizard"
        );
        assert_eq!(
            std::fs::metadata(s.join("home/alice"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert!(rd(".lange-chown").contains("1000 1000 home/alice"));
    }

    #[test]
    fn provisioning_rejects_bad_input() {
        for (u, h, host) in [
            (Some("root"), Some("$6$a$b"), None),
            (Some("Bad Name"), Some("$6$a$b"), None),
            (Some("1abc"), Some("$6$a$b"), None),
            (Some("alice"), None, None),
            (Some("alice"), Some("plaintext"), None),
            (None, None, Some("bad host!")),
        ] {
            let s = stage_with_accounts("bad");
            assert!(
                provision(&s, &prov(u, h, host)).is_err(),
                "{u:?} {h:?} {host:?} must be rejected"
            );
        }
    }

    #[test]
    fn detects_the_merged_usr_self_link() {
        let s = tmp("loop");
        std::fs::create_dir_all(s.join("usr/bin")).unwrap();
        symlink("usr/bin", s.join("bin")).unwrap();
        symlink("usr/bin", s.join("sbin")).unwrap();
        // alpine ships /bin/udevadm (file) and /sbin/udevadm -> /bin/udevadm: merged, the link points at itself
        symlink("/bin/udevadm", s.join("usr/bin/udevadm")).unwrap();
        std::fs::write(s.join("usr/bin/busybox"), "x").unwrap();
        symlink("/bin/busybox", s.join("usr/bin/ls")).unwrap();
        assert!(points_to_itself(&s, &s.join("usr/bin/udevadm")));
        assert!(
            !points_to_itself(&s, &s.join("usr/bin/ls")),
            "an applet link to a real file is fine"
        );
        let mut found = Vec::new();
        symlink_loops(&s, &s, &mut found);
        assert_eq!(found, vec![s.join("usr/bin/udevadm")]);
    }

    #[test]
    fn tar_keeps_modes_but_owns_everything_by_root() {
        let s = tmp("tar");
        std::fs::create_dir_all(s.join("etc")).unwrap();
        std::fs::create_dir_all(s.join("root")).unwrap();
        std::fs::set_permissions(s.join("root"), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(s.join("etc/shadow"), "x").unwrap();
        std::fs::set_permissions(s.join("etc/shadow"), std::fs::Permissions::from_mode(0o600))
            .unwrap();
        std::fs::write(s.join("doas"), "x").unwrap();
        std::fs::set_permissions(s.join("doas"), std::fs::Permissions::from_mode(0o4755)).unwrap();
        symlink("doas", s.join("sudo")).unwrap();
        let mut buf = Vec::new();
        {
            let mut b = tar::Builder::new(&mut buf);
            append_tree(&mut b, &s, Path::new("")).unwrap();
            b.finish().unwrap();
        }
        let mut seen = std::collections::HashMap::new();
        for e in tar::Archive::new(&buf[..]).entries().unwrap() {
            let e = e.unwrap();
            let h = e.header();
            assert_eq!((h.uid().unwrap(), h.gid().unwrap()), (0, 0));
            seen.insert(
                e.path().unwrap().to_string_lossy().into_owned(),
                h.mode().unwrap() & 0o7777,
            );
        }
        assert_eq!(seen["etc/shadow"], 0o600);
        assert_eq!(seen["root"], 0o700);
        assert_eq!(seen["doas"], 0o4755, "setuid must survive");
        assert!(seen.contains_key("sudo"));
    }

    #[test]
    fn group_membership_is_added_once_per_group() {
        let g = replace_group_member("wheel:x:10:\nvideo:x:12:bob\n", "video", "alice");
        assert!(g.contains("video:x:12:bob,alice"));
        assert!(g.contains("wheel:x:10:\n"));
    }

    #[test]
    fn work_dirs_are_private_and_unique() {
        let a = private_work_dir().unwrap();
        let b = private_work_dir().unwrap();
        assert_ne!(a, b);
        assert_eq!(
            std::fs::metadata(&a).unwrap().permissions().mode() & 0o777,
            0o700
        );
        std::fs::remove_dir_all(a).unwrap();
        std::fs::remove_dir_all(b).unwrap();
    }

    #[test]
    fn every_image_manifest_is_consistent() {
        let images = Path::new(env!("CARGO_MANIFEST_DIR")).join("../lang-repo/images");
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../lang-repo/core");
        let mut n = 0;
        for e in std::fs::read_dir(&images).unwrap() {
            let path = e.unwrap().path();
            if path.extension().map(|x| x != "toml").unwrap_or(true) {
                continue;
            }
            let name = path.file_stem().unwrap().to_str().unwrap().to_string();
            let m = merged(&images, &name).unwrap_or_else(|e| panic!("{name}: {e:#}"));
            for p in &m.packages {
                assert!(
                    repo.join(p).join("recipe.toml").exists(),
                    "{name}: unknown lang package '{p}'"
                );
            }
            for inc in m.include.iter().chain(&m.editions) {
                assert!(
                    images.join(format!("{inc}.toml")).exists(),
                    "{name}: unknown manifest '{inc}'"
                );
            }
            assert!(
                m.apk.iter().all(|p| !p.trim().is_empty()),
                "{name}: empty apk name"
            );
            for sv in &m.services {
                let (lvl, svc) = sv
                    .split_once(':')
                    .unwrap_or_else(|| panic!("{name}: service '{sv}' needs <runlevel>:<name>"));
                assert!(!lvl.is_empty() && !svc.is_empty());
            }
            // full editions need the basics and exactly one kernel
            if m.apk.len() > 20 {
                assert!(
                    m.apk.iter().any(|p| p == "xfsprogs"),
                    "{name}: missing the filesystem basics"
                );
            }
            let kernels = m
                .packages
                .iter()
                .filter(|p| p.starts_with("linux-kernel"))
                .count();
            assert!(kernels <= 1, "{name}: more than one kernel package");
            n += 1;
        }
        assert!(n >= 8, "found only {n} manifests");
    }

    #[test]
    fn every_stack_is_well_formed_and_its_shell_parses() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../lang-repo/core/base-system/src/usr/share/lange/stacks");
        let mut names = Vec::new();
        for e in std::fs::read_dir(&dir).unwrap() {
            let p = e.unwrap().path();
            if p.extension().map(|x| x == "stack").unwrap_or(false) {
                names.push(p.file_stem().unwrap().to_string_lossy().into_owned());
            }
        }
        assert!(names.len() >= 20, "found {} stacks", names.len());
        for n in &names {
            let text = std::fs::read_to_string(dir.join(format!("{n}.stack"))).unwrap();
            let val = |k: &str| {
                text.lines().find_map(|l| {
                    l.strip_prefix(&format!("{k}="))
                        .map(|v| v.trim_matches('"').to_string())
                })
            };
            assert!(
                val("DESCRIPTION").is_some_and(|d| !d.is_empty()),
                "{n}: DESCRIPTION"
            );
            assert!(val("CATEGORY").is_some(), "{n}: CATEGORY");
            for inc in val("INCLUDES").unwrap_or_default().split_whitespace() {
                assert!(
                    names.iter().any(|x| x == inc),
                    "{n}: includes unknown stack '{inc}'"
                );
            }
            for pkg in val("APK").unwrap_or_default().split_whitespace() {
                assert!(
                    pkg.chars()
                        .all(|c| c.is_ascii_alphanumeric() || "-._+".contains(c)),
                    "{n}: odd package name '{pkg}'"
                );
            }
            // the definition is sourced by root: it must at least be valid shell
            let ok = Command::new("sh")
                .arg("-n")
                .arg(dir.join(format!("{n}.stack")))
                .status()
                .unwrap()
                .success();
            assert!(ok, "{n}: shell syntax error");
        }
        // no stack may open a port by itself: publishing is always the user's explicit --open
        for n in &names {
            let text = std::fs::read_to_string(dir.join(format!("{n}.stack"))).unwrap();
            // only the code that runs (post), not the documentation in NOTES
            let code = text.split("post()").nth(1).unwrap_or("");
            assert!(
                !code.contains("lange-firewall") && !code.contains("nft "),
                "{n}: stacks must not open ports on their own"
            );
        }
    }
}
