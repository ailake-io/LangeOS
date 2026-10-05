//! `lang image build` (spec §5.4): assembles a rootfs from the file lists of the
//! installed packages named in <images>/<target>.toml, then packs it. Fails when
//! the result exceeds the target's `max_mb` (size regressions are build errors).

use crate::db::{self, FileKind};
use anyhow::{bail, Context, Result};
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
    /// OpenRC services to enable, as "<runlevel>:<service>" (e.g. "default:dropbear").
    #[serde(default)]
    services: Vec<String>,
}

fn dir_size(p: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(p) else { return 0 };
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
        let pkg = db::get(root, name)?.with_context(|| format!("package '{name}' is not installed in {}", root.display()))?;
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
                    std::fs::copy(root.join(rel), &to).with_context(|| format!("copy {}", f.path))?;
                    // the write cleared setuid/setgid (e.g. doas): reapply the source mode
                    std::fs::set_permissions(&to, std::fs::metadata(root.join(rel))?.permissions())?;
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
    for args in [vec!["update"], [vec!["add"], if arch.is_some() { vec!["--no-scripts"] } else { vec![] }, pkgs.iter().map(String::as_str).collect()].concat()] {
        let ok = Command::new("unshare")
            .args(["--user", "--map-root-user", "--map-auto"])
            .arg(root.join("usr/bin/apk"))
            .arg("--root").arg(stage)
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
    let Ok(t) = std::fs::read_link(link) else { return false };
    let abs = if t.is_absolute() { stage.join(t.strip_prefix("/").unwrap()) } else { link.parent().unwrap().join(t) };
    let mut norm = PathBuf::new();
    for c in abs.components() {
        match c {
            std::path::Component::ParentDir => { norm.pop(); }
            c => norm.push(c),
        }
    }
    let fold = |p: &Path| match p.strip_prefix(stage) {
        Ok(r) if r.starts_with("bin") || r.starts_with("sbin") => stage.join("usr/bin").join(r.components().skip(1).collect::<PathBuf>()),
        _ => p.to_path_buf(),
    };
    fold(&norm) == fold(link)
}

fn symlink_loops(stage: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        match e.file_type() {
            Ok(t) if t.is_symlink() && points_to_itself(stage, &p) => out.push(p),
            Ok(t) if t.is_dir() => symlink_loops(stage, &p, out),
            _ => {}
        }
    }
}

/// A fresh 0700 directory under the temp dir. `create_dir` fails on an existing path, so a name
/// pre-created (or symlinked) by another user in a shared /tmp can never be reused.
fn private_work_dir() -> Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    for attempt in 0..100u32 {
        let dir = std::env::temp_dir().join(format!("lang-image-{}-{}-{}", std::process::id(), nanos, attempt));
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
    for d in ["usr/bin", "usr/lib", "usr/libexec"] {
        symlink_loops(stage, &stage.join(d), &mut loops);
    }
    if loops.is_empty() {
        return Ok(());
    }
    let owners = crate::apkdb::load(stage)?.files;
    for link in loops {
        let rel = format!("/{}", link.strip_prefix(stage)?.to_string_lossy());
        // apk records /bin/x or /sbin/x for what we see as /usr/bin/x (merged-usr)
        let base = link.file_name().unwrap().to_string_lossy();
        let pkg = [rel.clone(), format!("/bin/{base}"), format!("/sbin/{base}")]
            .iter().find_map(|k| owners.get(k)).with_context(|| format!("{rel} is a symlink loop with no apk owner"))?;
        let dl = work.join("fetch");
        std::fs::create_dir_all(&dl)?;
        let ok = Command::new("unshare").args(["--user", "--map-root-user"]).arg(root.join("usr/bin/apk"))
            .arg("--root").arg(stage).args(["--no-cache", "fetch", "-o"]).arg(&dl).arg(pkg).status()?;
        if !ok.success() {
            bail!("apk fetch {pkg} failed");
        }
        let ex = work.join(format!("ex-{pkg}"));
        std::fs::create_dir_all(&ex)?;
        let apk = std::fs::read_dir(&dl)?.flatten().map(|e| e.path()).find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&format!("{pkg}-")))).context("fetched .apk not found")?;
        Command::new("tar").arg("-xzif").arg(&apk).arg("-C").arg(&ex).stderr(std::process::Stdio::null()).status()?;
        let name = link.file_name().unwrap();
        let real = ["sbin", "bin", "usr/sbin", "lib", "usr/lib"].iter().map(|d| ex.join(d).join(name)).find(|p| p.is_file() && !p.is_symlink())
            .with_context(|| format!("real file for {rel} not found in {pkg}"))?;
        std::fs::remove_file(&link)?;
        std::fs::copy(&real, &link)?;
        println!("  fixed symlink loop {rel} (from {pkg})");
    }
    Ok(())
}

/// A foreign-architecture busybox cannot create its own applet links (its post-install script
/// cannot run here), so list the applets with qemu-user and link them to /bin/busybox.
fn link_busybox_applets(stage: &Path, qemu: &str) -> Result<()> {
    let out = Command::new(qemu).arg("-L").arg(stage).arg(stage.join("usr/bin/busybox")).arg("--list-full").output()
        .with_context(|| format!("running {qemu} (qemu-user) for the busybox applet list"))?;
    anyhow::ensure!(out.status.success(), "busybox --list-full failed under {qemu}");
    for rel in String::from_utf8_lossy(&out.stdout).lines().filter(|l| !l.is_empty()) {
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

fn enable_services(stage: &Path, services: &[String]) -> Result<()> {
    for sv in services {
        let (level, name) = sv.split_once(':').with_context(|| format!("service '{sv}' must be <runlevel>:<name>"))?;
        let dir = stage.join("etc/runlevels").join(level);
        std::fs::create_dir_all(&dir)?;
        let link = dir.join(name);
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(format!("/etc/init.d/{name}"), link)?;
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
    group_file.lines().map(|l| {
        if l.starts_with(&format!("{group}:")) {
            let sep = if l.ends_with(':') { "" } else { "," };
            format!("{l}{sep}{user}")
        } else { l.to_string() }
    }).collect::<Vec<_>>().join("\n") + "\n"
}

fn provision(stage: &Path, p: &Provision) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let key = match p.ssh_key {
        Some(f) => {
            let k = std::fs::read_to_string(f).with_context(|| format!("reading {}", f.display()))?;
            anyhow::ensure!(["ssh-", "ecdsa-", "sk-"].iter().any(|x| k.trim_start().starts_with(x)), "{} is not an SSH public key", f.display());
            Some(k.trim_end().to_string() + "\n")
        }
        None => None,
    };
    if let Some(h) = p.hostname {
        anyhow::ensure!(!h.is_empty() && h.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'), "invalid hostname '{h}'");
        std::fs::write(stage.join("etc/hostname"), format!("{h}\n"))?;
    }
    let mut chown = String::new();
    // the key goes to the new user, or to root when there is no user (key-only root, cloud style)
    let (key_home, key_owner): (String, (u32, u32)) = match p.user {
        Some(u) => {
            anyhow::ensure!(u != "root" && !u.is_empty() && u.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_') && !u.starts_with(|c: char| c.is_ascii_digit() || c == '-'), "invalid user name '{u}'");
            let hash = p.password_hash.context("--user needs --password-hash (e.g. from `mkpasswd -m sha512`)")?;
            anyhow::ensure!(hash.starts_with("$6$") || hash.starts_with("$5$") || hash.starts_with("$y$"), "--password-hash must be a crypt(3) sha256/sha512/yescrypt hash");
            let append = |f: &str, line: String| -> Result<()> {
                let path = stage.join(f);
                let old = std::fs::read_to_string(&path)?;
                std::fs::write(&path, old.trim_end().to_string() + "\n" + &line + "\n")?;
                Ok(())
            };
            append("etc/passwd", format!("{u}:x:1000:1000:{u}:/home/{u}:/bin/sh"))?;
            append("etc/shadow", format!("{u}:{hash}:19000:0:99999:7:::"))?;
            append("etc/group", format!("{u}:x:1000:"))?;
            let gp = stage.join("etc/group");
            let mut g = std::fs::read_to_string(&gp)?;
            for grp in ["wheel", "audio", "video", "input", "seat"] {
                g = replace_group_member(&g, grp, u);
            }
            std::fs::write(&gp, g)?;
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
        std::fs::set_permissions(ssh.join("authorized_keys"), std::fs::Permissions::from_mode(0o600))?;
        if key_owner.0 != 0 {
            chown.push_str(&format!("{} {} {}/.ssh\n", key_owner.0, key_owner.1, key_home));
        }
    }
    // dropbear: never root with a password; no passwords at all when a key was provisioned
    if stage.join("etc/init.d/dropbear").exists() {
        std::fs::create_dir_all(stage.join("etc/conf.d"))?;
        let opts = match (&key, p.user) { (Some(_), _) => if p.user.is_some() { "-s -w" } else { "-s" }, (None, _) => "-w" };
        std::fs::write(stage.join("etc/conf.d/dropbear"), format!("DROPBEAR_OPTS=\"{opts}\"\n"))?;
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

pub fn build(root: &Path, images: &Path, target: &str, out: Option<PathBuf>, prov: &Provision, lang_bin: Option<&Path>) -> Result<()> {
    let mpath = images.join(format!("{target}.toml"));
    let m: Manifest = toml::from_str(&std::fs::read_to_string(&mpath).with_context(|| format!("reading {}", mpath.display()))?)?;
    let work = private_work_dir()?;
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
        let lb = lang_bin.context("this target needs --lang-bin (the cross-compiled lang for the target architecture)")?;
        std::fs::copy(lb, stage_dir.join("usr/bin/lang"))?;
        std::fs::set_permissions(stage_dir.join("usr/bin/lang"), std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    }
    enable_services(&stage_dir, &m.services)?;
    provision(&stage_dir, prov)?;
    let kind = m.kind.as_deref().unwrap_or(target);
    let out = out.unwrap_or_else(|| PathBuf::from(format!("langeos-{target}.{}", match kind { "qcow2" => "qcow2", "iso" => "iso", "rpi" => "img", _ => "tar" })));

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
            let ok = Command::new("sh").arg(images.join("mkimage.sh")).arg(&stage_dir).arg(&raw).arg(m.disk_mb.unwrap_or(1024).to_string()).status()?;
            if !ok.success() {
                bail!("mkimage.sh failed");
            }
            let ok = Command::new("qemu-img").args(["convert", "-c", "-O", "qcow2"]).arg(&raw).arg(&out).status()?;
            if !ok.success() {
                bail!("qemu-img convert failed");
            }
            std::fs::metadata(&out)?.len()
        }
        "rpi" => {
            let ok = Command::new("sh").arg(images.join("mkimage-rpi.sh")).arg(&stage_dir).arg(&out).arg(m.disk_mb.unwrap_or(2048).to_string()).status()?;
            if !ok.success() {
                bail!("mkimage-rpi.sh failed");
            }
            // report the used size, not the sparse file's length
            dir_size(&stage_dir)
        }
        "iso" => {
            let ok = Command::new("sh").arg(images.join("mkiso.sh")).arg(&stage_dir).arg(&out).status()?;
            if !ok.success() {
                bail!("mkiso.sh failed");
            }
            std::fs::metadata(&out)?.len()
        }
        _ => bail!("unknown image kind '{kind}' (docker, wsl, qcow2, iso, rpi)"),
    };
    let _ = std::fs::remove_dir_all(&work);
    let mb = size / 1024 / 1024;
    println!("{}: {} MB (limit {} MB)", out.display(), mb, m.max_mb);
    if mb > m.max_mb {
        std::fs::remove_file(&out).ok();
        bail!("{target} image is {mb} MB, over the {} MB limit", m.max_mb);
    }
    Ok(())
}
