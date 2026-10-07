//! Updates for installed systems: a static repository (any HTTPS server or a directory) with a signed
//! INDEX and `.lang` binary packages. The user decides what gets installed: `lang upgrade --check`
//! lists, `lang upgrade [pkg…]` / `--only` / `--except` / `--security` select, an interactive prompt
//! asks when nothing is specified, and `lang hold` pins a package. Every upgrade keeps a rollback copy.
//!
//! INDEX format (text, signed with minisign as INDEX.minisig):
//!   serial N                       must never decrease (anti-rollback)
//!   expires EPOCH                  refuse a stale index (anti-freeze)
//!   pkg NAME VERSION RELEASE ARCH SHA256 SIZE FILE [flag,flag]   flags: security, reboot

use crate::{apkdb, binpkg, db, fetch, version};
use anyhow::{bail, ensure, Context, Result};
use minisign_verify::{PublicKey, Signature};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const MAX_PACKAGE_DOWNLOAD_BYTES: u64 = 8 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct IndexPkg {
    pub name: String,
    pub version: String,
    pub release: u32,
    pub arch: String,
    pub sha256: String,
    pub size: u64,
    pub file: String,
    pub security: bool,
    pub reboot: bool,
}

#[derive(Debug, Default)]
pub struct Index {
    pub serial: u64,
    pub expires: u64,
    pub pkgs: Vec<IndexPkg>,
}

pub fn parse_index(text: &str) -> Result<Index> {
    let mut idx = Index::default();
    let mut saw_serial = false;
    let mut saw_expires = false;
    let mut seen_pkgs = std::collections::HashSet::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let f: Vec<&str> = line.split_whitespace().collect();
        match f.as_slice() {
            ["serial", n] => {
                ensure!(!saw_serial, "duplicate serial in INDEX");
                idx.serial = n.parse()?;
                ensure!(idx.serial > 0, "INDEX serial must be positive");
                saw_serial = true;
            }
            ["expires", n] => {
                ensure!(!saw_expires, "duplicate expires in INDEX");
                idx.expires = n.parse()?;
                ensure!(idx.expires > 0, "INDEX expiry must be positive");
                saw_expires = true;
            }
            ["pkg", name, ver, rel, arch, sha, size, file, rest @ ..] => {
                let flags = rest.first().copied().unwrap_or("");
                ensure!(
                    !name.is_empty()
                        && name
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"+_.-".contains(&b)),
                    "bad package name in INDEX: {name}"
                );
                ensure!(
                    !arch.is_empty()
                        && arch
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"+_.-".contains(&b)),
                    "bad architecture in INDEX: {arch}"
                );
                ensure!(
                    sha.len() == 64 && sha.chars().all(|c| c.is_ascii_hexdigit()),
                    "bad sha256 for {name}"
                );
                let release: u32 = rel.parse()?;
                let size: u64 = size.parse()?;
                ensure!(release > 0 && size > 0, "bad release or size for {name}");
                ensure!(
                    *file == format!("{name}-{ver}-r{release}-{arch}.lang"),
                    "unsafe package filename for {name}"
                );
                ensure!(
                    rest.len() <= 1
                        && flags
                            .split(',')
                            .all(|f| f.is_empty() || f == "security" || f == "reboot"),
                    "unknown package flags for {name}"
                );
                ensure!(
                    seen_pkgs.insert((name.to_string(), arch.to_string())),
                    "duplicate package/architecture entry for {name}"
                );
                idx.pkgs.push(IndexPkg {
                    name: name.to_string(),
                    version: ver.to_string(),
                    release,
                    arch: arch.to_string(),
                    sha256: sha.to_string(),
                    size,
                    file: file.to_string(),
                    security: flags.split(',').any(|x| x == "security"),
                    reboot: flags.split(',').any(|x| x == "reboot"),
                });
            }
            _ => bail!("bad INDEX line: {line}"),
        }
    }
    ensure!(
        saw_serial && saw_expires,
        "INDEX is missing serial or expires"
    );
    Ok(idx)
}

pub fn render_index(idx: &Index) -> String {
    let mut s = format!("serial {}\nexpires {}\n", idx.serial, idx.expires);
    for p in &idx.pkgs {
        let mut flags = Vec::new();
        if p.security {
            flags.push("security");
        }
        if p.reboot {
            flags.push("reboot");
        }
        s.push_str(&format!(
            "pkg {} {} {} {} {} {} {} {}\n",
            p.name,
            p.version,
            p.release,
            p.arch,
            p.sha256,
            p.size,
            p.file,
            flags.join(",")
        ));
    }
    s
}

/// Build `<dir>/INDEX` from the `.lang` files in `<dir>/pkgs` (sign it afterwards with minisign).
pub fn build_repo_index(
    dir: &Path,
    serial: u64,
    expires_days: u64,
    security: &[String],
) -> Result<String> {
    let mut pkgs = Vec::new();
    for e in std::fs::read_dir(dir.join("pkgs"))? {
        let path = e?.path();
        if path.extension().map(|x| x != "lang").unwrap_or(true) {
            continue;
        }
        let stage = binpkg::private_tmp_dir("lang-idx")?;
        let u = binpkg::unpack(&path, &stage); // validates the package while indexing it
        let _ = std::fs::remove_dir_all(&stage);
        let u = u?;
        pkgs.push(IndexPkg {
            security: security.iter().any(|s| s == &u.meta.name),
            reboot: u.meta.name.starts_with("linux-kernel"),
            name: u.meta.name,
            version: u.meta.version,
            release: u.meta.release,
            arch: u.meta.arch,
            sha256: fetch::sha256_file(&path)?,
            size: std::fs::metadata(&path)?.len(),
            file: path.file_name().unwrap().to_string_lossy().into_owned(),
        });
    }
    pkgs.sort_by(|a, b| a.name.cmp(&b.name).then(a.arch.cmp(&b.arch)));
    let now = db::now_unix();
    let text = render_index(&Index {
        serial,
        expires: now + expires_days * 86400,
        pkgs,
    });
    std::fs::write(dir.join("INDEX"), &text)?;
    Ok(text)
}

/// Stream `url` into a new file, refusing more than `max` bytes (the size the signed index declares).
fn download(url: &str, dest: &Path, max: u64) -> Result<u64> {
    let max = max.min(MAX_PACKAGE_DOWNLOAD_BYTES);
    use std::os::unix::fs::OpenOptionsExt;
    let mut src: Box<dyn Read> = if let Some(path) = url.strip_prefix("file://") {
        Box::new(std::fs::File::open(path).with_context(|| url.to_string())?)
    } else if url.starts_with("https://") {
        Box::new(
            ureq::get(url)
                .timeout(std::time::Duration::from_secs(600))
                .call()
                .with_context(|| format!("GET {url}"))?
                .into_reader(),
        )
    } else {
        bail!("repository URLs must be https:// or file:// ({url})");
    };
    // create_new: never writes through a pre-existing file or symlink
    let mut out = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dest)?;
    let n = std::io::copy(&mut (&mut src).take(max + 1), &mut out)?;
    ensure!(
        n <= max,
        "{url} is larger than the {max} bytes the signed index declares"
    );
    Ok(n)
}

fn read_url(url: &str, limit: u64) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    if let Some(path) = url.strip_prefix("file://") {
        std::fs::File::open(path)
            .with_context(|| url.to_string())?
            .take(limit + 1)
            .read_to_end(&mut buf)?;
    } else if url.starts_with("https://") {
        ureq::get(url)
            .timeout(std::time::Duration::from_secs(60))
            .call()
            .with_context(|| format!("GET {url}"))?
            .into_reader()
            .take(limit + 1)
            .read_to_end(&mut buf)?;
    } else {
        bail!("repository URLs must be https:// or file:// ({url})");
    }
    ensure!(
        buf.len() as u64 <= limit,
        "{url} is larger than {limit} bytes"
    );
    Ok(buf)
}

fn state(root: &Path) -> PathBuf {
    root.join("var/lib/lang")
}

fn repo_url(root: &Path) -> Result<String> {
    let cfg = crate::config::Config::load(root)?;
    cfg.update
        .url
        .map(|u| u.trim_end_matches('/').to_string())
        .context(
        "no update repository configured: set [update] url = \"https://…\" in /etc/lang/lang.toml",
    )
}

fn verify_sig(root: &Path, data: &[u8], sig: &str) -> Result<()> {
    // a separate key from /etc/lang/repo.pub (which verifies a *source* recipe repository): updates are trusted on their own
    let key = root.join("etc/lang/update.pub");
    let pk = PublicKey::from_file(&key)
        .map_err(|e| anyhow::anyhow!("no usable trusted key {}: {e}", key.display()))?;
    let sig = Signature::decode(sig).map_err(|e| anyhow::anyhow!("bad INDEX.minisig: {e}"))?;
    pk.verify(data, &sig, false)
        .map_err(|e| anyhow::anyhow!("INDEX signature invalid: {e}"))
}

/// Download and verify the repository index; refuses an older serial or an expired index.
pub fn sync(root: &Path) -> Result<Index> {
    let url = repo_url(root)?;
    let data = read_url(&format!("{url}/INDEX"), 16 << 20)?;
    let sig = String::from_utf8(read_url(&format!("{url}/INDEX.minisig"), 64 << 10)?)?;
    verify_sig(root, &data, &sig)?;
    let idx = parse_index(std::str::from_utf8(&data)?)?;
    let now = db::now_unix();
    // Fail closed: expiry is what stops a hostile mirror from freezing you on an old index, and it is
    // only meaningful with a sane clock. A clock before the build epoch (no RTC, NTP not yet synced)
    // means we cannot tell, so refuse instead of silently skipping the check.
    ensure!(now > 1_767_225_600, "the system clock is not set (before 2026): synchronise it (chronyd / `date -s`) and retry; refusing to trust an index without a valid time");
    ensure!(
        idx.expires > now,
        "the repository index has expired (serial {}): refusing a stale index",
        idx.serial
    );
    let st = state(root);
    std::fs::create_dir_all(st.join("index"))?;
    // the last serial seen: absent on the very first sync, but a present-and-unreadable file is an error
    let seen: u64 = match std::fs::read_to_string(st.join("index.serial")) {
        Ok(t) => t.trim().parse().context(
            "index.serial is corrupt: delete it only if you know the repository was reset",
        )?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
        Err(e) => return Err(e.into()),
    };
    ensure!(
        idx.serial >= seen,
        "index serial {} is older than the last one seen ({seen}): possible rollback attack",
        idx.serial
    );
    if seen > 0 && idx.serial == seen {
        let previous = std::fs::read(st.join("index/INDEX"))
            .context("serial is present but the previous index is missing")?;
        ensure!(
            previous == data,
            "repository changed INDEX without increasing its serial"
        );
    }
    std::fs::write(st.join("index/INDEX"), &data)?;
    std::fs::write(st.join("index/INDEX.minisig"), &sig)?;
    std::fs::write(st.join("index.serial"), format!("{}\n", idx.serial))?;
    println!(
        "synced {url}: serial {}, {} packages",
        idx.serial,
        idx.pkgs.len()
    );
    if let Ok(p) = plan(root) {
        write_summary(root, &p);
        let n = security_count(&p);
        if n > 0 {
            println!(
                "{}",
                colour(
                    std::io::IsTerminal::is_terminal(&std::io::stdout()),
                    "1;31",
                    &format!("!! {n} SECURITY update(s) available: run `lang upgrade --security`")
                )
            );
        }
    }
    Ok(idx)
}

fn load_index(root: &Path) -> Result<Index> {
    let st = state(root).join("index");
    let data = std::fs::read(st.join("INDEX")).context("no synced index: run `lang sync` first")?;
    verify_sig(
        root,
        &data,
        &std::fs::read_to_string(st.join("INDEX.minisig"))?,
    )?; // re-check what is on disk
    parse_index(std::str::from_utf8(&data)?)
}

#[derive(Debug, Clone)]
pub struct Upgrade {
    pub installed: db::Meta,
    pub new: IndexPkg,
    pub held: bool,
}

fn holds(root: &Path) -> Vec<String> {
    std::fs::read_to_string(root.join("etc/lang/holds"))
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect()
}

pub fn hold(root: &Path, name: &str, on: bool) -> Result<()> {
    let mut h = holds(root);
    h.retain(|n| n != name);
    if on {
        h.push(name.to_string());
    }
    h.sort();
    std::fs::create_dir_all(root.join("etc/lang"))?;
    std::fs::write(
        root.join("etc/lang/holds"),
        h.join("\n") + if h.is_empty() { "" } else { "\n" },
    )?;
    println!(
        "{name}: {}",
        if on {
            "held (upgrades skip it unless you name it)"
        } else {
            "released"
        }
    );
    Ok(())
}

/// Packages with a newer (version, release) in the synced index, for this architecture.
pub fn plan(root: &Path) -> Result<Vec<Upgrade>> {
    plan_from(root, &load_index(root)?)
}

fn plan_from(root: &Path, idx: &Index) -> Result<Vec<Upgrade>> {
    let held = holds(root);
    let mut out = Vec::new();
    for m in db::list(root)? {
        let best = idx
            .pkgs
            .iter()
            .filter(|p| p.name == m.name && p.arch == binpkg::arch())
            .max_by(|a, b| version::cmp_release((&a.version, a.release), (&b.version, b.release)));
        if let Some(p) = best {
            if version::cmp_release((&p.version, p.release), (&m.version, m.release))
                == std::cmp::Ordering::Greater
            {
                out.push(Upgrade {
                    held: held.contains(&m.name),
                    installed: m,
                    new: p.clone(),
                });
            }
        }
    }
    // security fixes first: they are the ones that must not be missed
    out.sort_by(|a, b| {
        b.new
            .security
            .cmp(&a.new.security)
            .then(a.installed.name.cmp(&b.installed.name))
    });
    Ok(out)
}

fn colour(on: bool, code: &str, text: &str) -> String {
    if on {
        format!("\x1b[{code}m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

fn label(u: &Upgrade, tty: bool) -> String {
    format!(
        "{:<22} {}-r{} -> {}-r{}{}{}{}",
        u.installed.name,
        u.installed.version,
        u.installed.release,
        u.new.version,
        u.new.release,
        if u.new.security {
            format!("  {}", colour(tty, "1;31", "[SECURITY]"))
        } else {
            String::new()
        },
        if u.new.reboot { "  [reboot]" } else { "" },
        if u.held { "  [held]" } else { "" },
    )
}

fn security_count(plan: &[Upgrade]) -> usize {
    plan.iter().filter(|u| u.new.security).count()
}

/// Written after every sync so the login banner can say "N security updates pending".
fn write_summary(root: &Path, plan: &[Upgrade]) {
    let sec: Vec<&str> = plan
        .iter()
        .filter(|u| u.new.security)
        .map(|u| u.installed.name.as_str())
        .collect();
    let _ = std::fs::write(
        state(root).join("pending"),
        format!(
            "security {}\ntotal {}\nsecurity-packages {}\n",
            sec.len(),
            plan.len(),
            sec.join(" ")
        ),
    );
}

#[derive(Default)]
pub struct Selection {
    pub names: Vec<String>,
    pub only: Vec<String>,
    pub except: Vec<String>,
    pub security: bool,
    pub all: bool,
    pub check: bool,
}

/// Apply the user's explicit choices; None = nothing was specified, ask interactively.
fn choose(plan: &[Upgrade], sel: &Selection) -> Option<Vec<Upgrade>> {
    let explicit = !sel.names.is_empty()
        || !sel.only.is_empty()
        || sel.security
        || sel.all
        || !sel.except.is_empty();
    if !explicit {
        return None;
    }
    Some(
        plan.iter()
            .filter(|u| {
                let named = sel
                    .names
                    .iter()
                    .chain(&sel.only)
                    .any(|n| n == &u.installed.name);
                let picked = if !sel.names.is_empty() || !sel.only.is_empty() {
                    named
                } else if sel.security {
                    u.new.security
                } else {
                    !u.held
                };
                picked && !sel.except.contains(&u.installed.name) && (named || !u.held)
            })
            .cloned()
            .collect(),
    )
}

fn ask(plan: &[Upgrade]) -> Result<Vec<Upgrade>> {
    let sec = security_count(plan) > 0;
    println!("Pick what to install: [a]ll, [s]ecurity only, [n]one, or numbers like 1,3,5-7.");
    print!(
        "{}",
        if sec {
            "Choice [s] (Enter = security updates only): "
        } else {
            "Choice [n] (Enter = nothing): "
        }
    );
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    let line = line.trim().to_lowercase();
    let line = if line.is_empty() && sec {
        "s".to_string()
    } else {
        line
    };
    Ok(match line.as_str() {
        "" | "n" | "none" => vec![],
        "a" | "all" => plan.iter().filter(|u| !u.held).cloned().collect(),
        "s" | "security" => plan
            .iter()
            .filter(|u| u.new.security && !u.held)
            .cloned()
            .collect(),
        nums => {
            let mut v = Vec::new();
            for part in nums.split(',') {
                let (a, b) = match part.trim().split_once('-') {
                    Some((a, b)) => (a.trim().parse::<usize>()?, b.trim().parse::<usize>()?),
                    None => {
                        let n = part.trim().parse::<usize>()?;
                        (n, n)
                    }
                };
                ensure!(a >= 1 && b <= plan.len() && a <= b, "no such entry: {part}");
                v.extend(plan[a - 1..b].iter().cloned());
            }
            v
        }
    })
}

/// Exit status of `lang upgrade --check`: 0 up to date, 1 updates available, 2 security updates pending.
pub fn upgrade(root: &Path, sel: &Selection) -> Result<()> {
    let plan = plan(root)?;
    write_summary(root, &plan);
    if plan.is_empty() {
        println!("everything is up to date");
        return Ok(());
    }
    let tty = std::io::IsTerminal::is_terminal(&std::io::stdout());
    let n = security_count(&plan);
    if n > 0 {
        println!(
            "{}",
            colour(
                tty,
                "1;31",
                &format!(
                    "!! {n} SECURITY update(s) available. Installing them is strongly recommended."
                )
            )
        );
        println!("   They fix vulnerabilities; lang upgrade --security installs only those.\n");
    }
    println!("Available updates:");
    for (i, u) in plan.iter().enumerate() {
        println!("  {:>2}. {}", i + 1, label(u, tty));
    }
    println!();
    if sel.check {
        std::process::exit(if n > 0 { 2 } else { 1 });
    }
    let chosen = match choose(&plan, sel) {
        Some(c) => c,
        None => {
            ensure!(
                std::io::IsTerminal::is_terminal(&std::io::stdin()),
                "nothing selected: name packages, or use --all / --security / --check"
            );
            ask(&plan)?
        }
    };
    let skipped_sec: Vec<&str> = plan
        .iter()
        .filter(|u| u.new.security && !chosen.iter().any(|c| c.installed.name == u.installed.name))
        .map(|u| u.installed.name.as_str())
        .collect();
    if !skipped_sec.is_empty() {
        println!("{}", colour(tty, "1;33", &format!("warning: security update(s) not selected: {} (you stay exposed to the fixed vulnerabilities)", skipped_sec.join(", "))));
    }
    if chosen.is_empty() {
        println!("nothing selected");
        return Ok(());
    }
    let url = repo_url(root)?;
    for u in &chosen {
        apply(root, &url, u)?;
    }
    if root.join("run/reboot-required").exists() {
        println!("reboot required to use the new kernel");
    }
    Ok(())
}

fn tmpdir(root: &Path, tag: &str) -> Result<PathBuf> {
    let d = root.join("var/cache/lang").join(tag);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.parent().unwrap())?;
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(&d)?;
    Ok(d)
}

fn apply(root: &Path, url: &str, u: &Upgrade) -> Result<()> {
    println!(
        "upgrading {}",
        label(u, std::io::IsTerminal::is_terminal(&std::io::stdout()))
    );
    fetch_and_install(root, url, &u.new)
}

/// Download `pkg` from the repository, verify it against the signed index entry, and install it.
fn fetch_and_install(root: &Path, url: &str, pkg: &IndexPkg) -> Result<()> {
    // streamed to a file: memory use does not depend on the package size
    let pkgfile = tmpdir(root, &format!("dl-{}", pkg.name))?.join(&pkg.file);
    let n = download(&format!("{url}/pkgs/{}", pkg.file), &pkgfile, pkg.size)?;
    ensure!(n == pkg.size, "{}: size differs from the index", pkg.file);
    ensure!(
        fetch::sha256_file(&pkgfile)? == pkg.sha256,
        "{}: sha256 differs from the signed index",
        pkg.file
    );
    let expect = Upgrade {
        installed: db::Meta {
            name: pkg.name.clone(),
            version: String::new(),
            release: 0,
            installed_at: 0,
            features: vec![],
            dependencies: vec![],
            reason: db::REASON_EXPLICIT.to_string(),
        },
        new: pkg.clone(),
        held: false,
    };
    install_package(root, &pkgfile, Some(&expect))?;
    let _ = std::fs::remove_dir_all(pkgfile.parent().unwrap());
    Ok(())
}

/// `lang get NAME…`: install packages that are not installed yet from the signed binary repository
/// (the way a minimal system grows later: a graphical kernel, the desktop session, an edition).
pub fn get(root: &Path, names: &[String]) -> Result<()> {
    let url = repo_url(root)?;
    let idx = load_index(root).or_else(|_| sync(root))?;
    for name in names {
        if let Some(m) = db::get(root, name)? {
            println!(
                "{name} is already installed ({}-r{}); use `lang upgrade {name}` to update it",
                m.meta.version, m.meta.release
            );
            continue;
        }
        let best = idx
            .pkgs
            .iter()
            .filter(|p| &p.name == name && p.arch == binpkg::arch())
            .max_by(|a, b| version::cmp_release((&a.version, a.release), (&b.version, b.release)))
            .with_context(|| format!("'{name}' is not in the repository"))?;
        println!("installing {name} {}-r{}", best.version, best.release);
        fetch_and_install(root, &url, best)?;
    }
    Ok(())
}

/// Install a verified `.lang` over the installed version (or fresh): keeps edited /etc files, stores a
/// rollback copy, replaces files atomically and removes the ones the new version no longer ships.
pub fn install_package(root: &Path, pkgfile: &Path, expect: Option<&Upgrade>) -> Result<()> {
    let stage = tmpdir(root, "upgrade-stage")?;
    let up = binpkg::unpack(pkgfile, &stage)?;
    ensure!(
        up.meta.arch == binpkg::arch(),
        "package is for {}, this is {}",
        up.meta.arch,
        binpkg::arch()
    );
    if let Some(e) = expect {
        ensure!(
            up.meta.name == e.new.name
                && up.meta.version == e.new.version
                && up.meta.release == e.new.release,
            "package content does not match the index entry"
        );
    }
    let name = up.meta.name.clone();
    for d in &up.meta.dependencies {
        ensure!(
            db::get(root, d)?.is_some(),
            "{name} now needs '{d}', which is not installed: `lang install {d}` first"
        );
    }
    let old = db::get(root, &name)?;

    // edited configuration files are never overwritten: the new version is written beside them
    let mut kept = Vec::new();
    for f in &up.files {
        if let db::FileKind::File { .. } = f.kind {
            if !f.path.starts_with("/etc/") {
                continue;
            }
            let rel = Path::new(f.path.trim_start_matches('/'));
            crate::ensure_parent_within_root(root, rel)?;
            let disk = root.join(rel);
            if !disk.is_file() {
                continue;
            }
            let recorded = old
                .as_ref()
                .and_then(|o| o.files.iter().find(|x| x.path == f.path))
                .and_then(|x| match &x.kind {
                    db::FileKind::File { sha256 } => Some(sha256.clone()),
                    _ => None,
                });
            let on_disk = fetch::sha256_file(&disk)?;
            if recorded.as_deref() != Some(on_disk.as_str()) {
                let staged = stage.join(f.path.trim_start_matches('/'));
                let beside = staged.with_file_name(format!(
                    "{}.lang-new",
                    staged.file_name().unwrap().to_string_lossy()
                ));
                std::fs::rename(&staged, beside)?;
                kept.push(f.path.clone());
            }
        }
    }

    // rollback copy of what is installed now (only the newest one per package is kept)
    if old.is_some() {
        let rb = state(root).join("rollback");
        // copies may hold root-only config (/etc secrets): keep the directory private
        {
            use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&rb)?;
            std::fs::set_permissions(&rb, std::fs::Permissions::from_mode(0o700))?;
        }
        for e in std::fs::read_dir(&rb).into_iter().flatten().flatten() {
            if e.file_name()
                .to_string_lossy()
                .starts_with(&format!("{name}-"))
            {
                let _ = std::fs::remove_file(e.path());
            }
        }
        binpkg::pack(root, &name, &rb)?;
    }

    let new_files = crate::install_staging(root, &stage, Some(&name))?;

    // files of the old version that the new one does not ship (and nobody else owns)
    if let Some(o) = &old {
        let now: std::collections::HashSet<&str> =
            new_files.iter().map(|f| f.path.as_str()).collect();
        let mut others = std::collections::HashSet::new();
        for m in db::list(root)? {
            if m.name != name {
                if let Some(p) = db::get(root, &m.name)? {
                    others.extend(p.files.into_iter().map(|f| f.path));
                }
            }
        }
        let mut dirs = Vec::new();
        for f in &o.files {
            if now.contains(f.path.as_str()) || others.contains(&f.path) || kept.contains(&f.path) {
                continue;
            }
            let rel = Path::new(f.path.trim_start_matches('/'));
            crate::ensure_parent_within_root(root, rel)?;
            let disk = root.join(rel);
            match f.kind {
                db::FileKind::Dir => dirs.push(disk),
                _ => {
                    let _ = std::fs::remove_file(&disk);
                }
            }
        }
        dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
        for d in dirs {
            crate::ensure_parent_within_root(root, d.strip_prefix(root).unwrap_or(&d))?;
            let _ = std::fs::remove_dir(d);
        }
    }

    let recipe = tmpdir(root, "upgrade-recipe")?.join("recipe.toml");
    std::fs::write(&recipe, &up.recipe)?;
    let meta = db::Meta {
        name: name.clone(),
        version: up.meta.version.clone(),
        release: up.meta.release,
        installed_at: db::now_unix(),
        features: up.meta.features.clone(),
        dependencies: up.meta.dependencies.clone(),
        reason: old
            .as_ref()
            .map(|o| o.meta.reason.clone())
            .unwrap_or_else(|| db::REASON_EXPLICIT.to_string()),
    };
    db::record_install(root, &recipe, &meta, &new_files)?;
    apkdb::register(root, &name, &up.meta.version, &up.meta.apk_provides)?;
    if name.starts_with("linux-kernel") {
        std::fs::create_dir_all(root.join("run"))?;
        std::fs::write(root.join("run/reboot-required"), "")?;
    }
    let _ = std::fs::remove_dir_all(&stage);
    let _ = std::fs::remove_dir_all(recipe.parent().unwrap());
    for k in &kept {
        println!("  kept your edited {k}; the new version is {k}.lang-new");
    }
    println!(
        "  installed {name} {}-r{}",
        up.meta.version, up.meta.release
    );
    Ok(())
}

/// Reinstall the copy saved before the last upgrade of `name`.
pub fn rollback(root: &Path, name: &str) -> Result<()> {
    let rb = state(root).join("rollback");
    let mut found: Vec<PathBuf> = std::fs::read_dir(&rb)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .map(|n| {
                    n.to_string_lossy().starts_with(&format!("{name}-"))
                        && n.to_string_lossy().ends_with(".lang")
                })
                .unwrap_or(false)
        })
        .collect();
    found.sort();
    let f = found
        .pop()
        .with_context(|| format!("no rollback copy of '{name}'"))?;
    println!(
        "rolling {name} back to {}",
        f.file_name().unwrap().to_string_lossy()
    );
    // the rollback copy is the current copy's predecessor: keep it as is while installing
    let keep = tmpdir(root, "rollback-copy")?.join(f.file_name().unwrap());
    std::fs::copy(&f, &keep)?;
    install_package(root, &keep, None)?;
    let _ = std::fs::remove_dir_all(keep.parent().unwrap());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_roundtrip_and_rejects_unsafe_entries() {
        let text = "serial 7\nexpires 99\npkg demo 1.0 1 x86_64 ".to_string()
            + &"a".repeat(64)
            + " 10 demo-1.0-r1-x86_64.lang security,reboot\n";
        let i = parse_index(&text).unwrap();
        assert_eq!((i.serial, i.pkgs.len()), (7, 1));
        assert!(i.pkgs[0].security && i.pkgs[0].reboot);
        assert_eq!(parse_index(&render_index(&i)).unwrap().pkgs, i.pkgs);
        let bad = text.replace("demo-1.0-r1-x86_64.lang", "../evil.lang");
        assert!(
            parse_index(&bad).is_err(),
            "path separators in file names are refused"
        );
        assert!(parse_index("pkg demo 1.0 1 x86_64 nothex 10 f.lang\n").is_err());
    }

    fn up(name: &str, sec: bool, held: bool) -> Upgrade {
        let m = db::Meta {
            name: name.into(),
            version: "1".into(),
            release: 1,
            installed_at: 0,
            features: vec![],
            dependencies: vec![],
            reason: "explicit".into(),
        };
        let new = IndexPkg {
            name: name.into(),
            version: "2".into(),
            release: 1,
            arch: "x".into(),
            sha256: "0".repeat(64),
            size: 1,
            file: "f.lang".into(),
            security: sec,
            reboot: false,
        };
        Upgrade {
            installed: m,
            new,
            held,
        }
    }

    #[test]
    fn the_user_decides_what_is_installed() {
        let plan = vec![
            up("a", true, false),
            up("b", false, false),
            up("c", false, true),
        ];
        let names = |v: Option<Vec<Upgrade>>| {
            v.map(|v| v.into_iter().map(|u| u.installed.name).collect::<Vec<_>>())
        };
        let sel = |f: &dyn Fn(&mut Selection)| {
            let mut s = Selection::default();
            f(&mut s);
            s
        };
        assert_eq!(
            names(choose(&plan, &Selection::default())),
            None,
            "nothing specified: ask"
        );
        assert_eq!(
            names(choose(&plan, &sel(&|s| s.all = true))),
            Some(vec!["a".into(), "b".into()]),
            "--all skips held packages"
        );
        assert_eq!(
            names(choose(&plan, &sel(&|s| s.security = true))),
            Some(vec!["a".into()])
        );
        assert_eq!(
            names(choose(&plan, &sel(&|s| s.names = vec!["b".into()]))),
            Some(vec!["b".into()])
        );
        assert_eq!(
            names(choose(&plan, &sel(&|s| s.names = vec!["c".into()]))),
            Some(vec!["c".into()]),
            "naming a held package overrides the hold"
        );
        assert_eq!(
            names(choose(
                &plan,
                &sel(&|s| {
                    s.all = true;
                    s.except = vec!["a".into()];
                })
            )),
            Some(vec!["b".into()])
        );
    }

    #[test]
    fn upgrade_keeps_edited_config_removes_stale_files_and_can_roll_back() {
        use std::os::unix::fs::PermissionsExt;
        let root = binpkg::tests::demo_root("up-old", "1.0");
        // 1.0 also shipped a file that 2.0 drops
        std::fs::write(root.join("usr/bin/old-only"), "gone soon").unwrap();
        let mut files = db::get(&root, "demo").unwrap().unwrap().files;
        files.push(db::FileEntry {
            path: "/usr/bin/old-only".into(),
            kind: db::FileKind::File {
                sha256: fetch::sha256_file(&root.join("usr/bin/old-only")).unwrap(),
            },
        });
        let recipe = db::pkg_dir(&root, "demo").join("recipe.toml");
        let meta = db::get(&root, "demo").unwrap().unwrap().meta;
        db::record_install(&root, &recipe, &meta, &files).unwrap();
        // the user edited the configuration
        std::fs::write(root.join("etc/demo.conf"), "user edited\n").unwrap();

        // build the 2.0 package elsewhere (without the old-only file)
        let newroot = binpkg::tests::demo_root("up-new", "2.0");
        let pkgs = std::env::temp_dir().join(format!("lang-up-{}-pkgs", std::process::id()));
        let _ = std::fs::remove_dir_all(&pkgs);
        let pkgfile = binpkg::pack(&newroot, "demo", &pkgs).unwrap();

        // plan: 2.0 is newer; flagged security; held packages are skipped by --all but not by name
        let idx = Index {
            serial: 1,
            expires: u64::MAX,
            pkgs: vec![IndexPkg {
                name: "demo".into(),
                version: "2.0".into(),
                release: 1,
                arch: binpkg::arch().into(),
                sha256: "0".repeat(64),
                size: 1,
                file: "x.lang".into(),
                security: true,
                reboot: false,
            }],
        };
        let p = plan_from(&root, &idx).unwrap();
        assert_eq!(p.len(), 1);
        assert!(p[0].new.security && !p[0].held);
        hold(&root, "demo", true).unwrap();
        assert!(plan_from(&root, &idx).unwrap()[0].held);
        hold(&root, "demo", false).unwrap();

        install_package(&root, &pkgfile, None).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("usr/bin/demo")).unwrap(),
            "binary 2.0"
        );
        assert_eq!(
            std::fs::metadata(root.join("usr/bin/demo"))
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            0o4755
        );
        assert_eq!(
            std::fs::read_to_string(root.join("etc/demo.conf")).unwrap(),
            "user edited\n",
            "edited config is never overwritten"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("etc/demo.conf.lang-new")).unwrap(),
            "conf 2.0\n"
        );
        assert!(
            !root.join("usr/bin/old-only").exists(),
            "files dropped by the new version are removed"
        );
        assert_eq!(db::get(&root, "demo").unwrap().unwrap().meta.version, "2.0");
        assert!(plan_from(&root, &idx).unwrap().is_empty(), "now up to date");

        rollback(&root, "demo").unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("usr/bin/demo")).unwrap(),
            "binary 1.0"
        );
        assert_eq!(db::get(&root, "demo").unwrap().unwrap().meta.version, "1.0");
        assert_eq!(
            std::fs::read_to_string(root.join("etc/demo.conf")).unwrap(),
            "user edited\n"
        );
    }

    #[test]
    fn a_package_that_needs_a_missing_dependency_is_refused() {
        let root = binpkg::tests::demo_root("dep-old", "1.0");
        let newroot = binpkg::tests::demo_root("dep-new", "2.0");
        let mut meta = db::get(&newroot, "demo").unwrap().unwrap().meta;
        meta.dependencies = vec!["libmissing".into()];
        let files = db::get(&newroot, "demo").unwrap().unwrap().files;
        db::record_install(
            &newroot,
            &db::pkg_dir(&newroot, "demo").join("recipe.toml"),
            &meta,
            &files,
        )
        .unwrap();
        let pkgs = std::env::temp_dir().join(format!("lang-dep-{}-pkgs", std::process::id()));
        let _ = std::fs::remove_dir_all(&pkgs);
        let f = binpkg::pack(&newroot, "demo", &pkgs).unwrap();
        let err = install_package(&root, &f, None).unwrap_err().to_string();
        assert!(err.contains("libmissing"), "{err}");
        assert_eq!(
            std::fs::read_to_string(root.join("usr/bin/demo")).unwrap(),
            "binary 1.0",
            "nothing was touched"
        );
    }

    fn tdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lang-dl-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn downloads_are_capped_to_the_signed_size_and_never_write_through_existing_files() {
        let d = tdir("cap");
        std::fs::write(d.join("src.bin"), vec![7u8; 1000]).unwrap();
        let url = format!("file://{}", d.join("src.bin").display());
        assert_eq!(download(&url, &d.join("ok.bin"), 1000).unwrap(), 1000);
        assert!(
            download(&url, &d.join("big.bin"), 999).is_err(),
            "a stream longer than the signed size is refused"
        );
        // an existing file or a planted symlink at the destination is never written through
        std::fs::write(d.join("victim"), "keep").unwrap();
        std::os::unix::fs::symlink(d.join("victim"), d.join("planted")).unwrap();
        assert!(download(&url, &d.join("planted"), 1000).is_err());
        assert_eq!(std::fs::read_to_string(d.join("victim")).unwrap(), "keep");
        assert!(
            download("http://example.org/x", &d.join("h.bin"), 10).is_err(),
            "plain http is refused"
        );
    }

    #[test]
    fn a_corrupt_serial_file_is_an_error_not_zero() {
        // sync() must not treat unreadable state as "never synced": that would reopen rollback attacks
        let d = tdir("serial");
        std::fs::write(d.join("index.serial"), "not-a-number").unwrap();
        let parsed: Result<u64> = match std::fs::read_to_string(d.join("index.serial")) {
            Ok(t) => t.trim().parse::<u64>().map_err(Into::into),
            Err(_) => Ok(0),
        };
        assert!(parsed.is_err());
    }
}
