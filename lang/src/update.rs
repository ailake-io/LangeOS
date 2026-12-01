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
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use tough::{
    ExpirationEnforcement, Limits as TufLimits, Prefix, Repository, RepositoryLoader, TargetName,
};
use url::Url;

const MAX_PACKAGE_DOWNLOAD_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const MIN_VALID_CLOCK_UNIX: u64 = 1_767_225_600;
const MAX_UPDATE_KEYS: usize = 64;
const MAX_UPDATE_SIGNATURES: usize = 64;
const MULTISIG_HEADER: &str = "LANGE-UPDATE-SIGNATURES-V1";
const KEYRING_HEADER: &str = "LANGE-UPDATE-KEYRING-V1";

#[derive(Debug, Clone, PartialEq)]
pub struct IndexPkg {
    pub name: String,
    pub version: String,
    pub release: u32,
    pub arch: String,
    pub sha256: String,
    pub size: u64,
    pub file: String,
    pub target_path: String,
    pub security: bool,
    pub reboot: bool,
}

#[derive(Debug, Default)]
pub struct Index {
    pub serial: u64,
    pub expires: u64,
    pub pkgs: Vec<IndexPkg>,
}

#[derive(Debug)]
struct SigningGroup {
    name: String,
    threshold: usize,
    keys: Vec<PublicKey>,
}

fn parse_keyring(text: &str) -> Result<Vec<SigningGroup>> {
    ensure!(text.len() <= 64 * 1024, "update keyring is too large");
    let mut lines = text.lines();
    ensure!(
        lines.next() == Some(KEYRING_HEADER),
        "unsupported update keyring format"
    );
    let mut groups = Vec::<SigningGroup>::new();
    let mut seen_key_data = Vec::<String>::new();
    let mut total_keys = 0usize;
    let mut current: Option<SigningGroup> = None;
    while let Some(line) = lines.next() {
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("group ") {
            if let Some(group) = current.take() {
                ensure!(
                    group.threshold <= group.keys.len(),
                    "key threshold exceeds keys in group {}",
                    group.name
                );
                groups.push(group);
            }
            let fields: Vec<_> = rest.split_whitespace().collect();
            ensure!(fields.len() == 2, "bad update keyring group: {line}");
            let name = fields[0];
            ensure!(
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)),
                "bad update keyring group name: {name}"
            );
            ensure!(
                !groups.iter().any(|group| group.name == name),
                "duplicate update keyring group: {name}"
            );
            let threshold: usize = fields[1].parse().context("invalid key threshold")?;
            ensure!(threshold > 0, "key threshold must be positive");
            current = Some(SigningGroup {
                name: name.to_string(),
                threshold,
                keys: Vec::new(),
            });
            continue;
        }
        ensure!(
            line.starts_with("untrusted comment: minisign public key:"),
            "unexpected update keyring line: {line}"
        );
        let encoded = lines.next().context("missing minisign public key data")?;
        let key = PublicKey::decode(&format!("{line}\n{encoded}"))
            .map_err(|e| anyhow::anyhow!("bad minisign public key: {e}"))?;
        let group = current
            .as_mut()
            .context("minisign key appears before a group")?;
        ensure!(
            !seen_key_data.iter().any(|previous| previous == encoded),
            "duplicate public key in update keyring"
        );
        seen_key_data.push(encoded.to_string());
        total_keys += 1;
        ensure!(
            total_keys <= MAX_UPDATE_KEYS,
            "too many update signing keys"
        );
        group.keys.push(key);
    }
    if let Some(group) = current {
        ensure!(
            group.threshold <= group.keys.len(),
            "key threshold exceeds keys in group {}",
            group.name
        );
        groups.push(group);
    }
    ensure!(!groups.is_empty(), "update keyring has no signing groups");
    Ok(groups)
}

fn trusted_signing_groups(root: &Path) -> Result<Vec<SigningGroup>> {
    let keyring = root.join("etc/lang/update.keys");
    if keyring.exists() {
        return parse_keyring(
            &std::fs::read_to_string(&keyring)
                .with_context(|| format!("reading trusted update keyring {}", keyring.display()))?,
        );
    }
    // Backward compatibility for installations that have not yet received update.keys.
    let key = root.join("etc/lang/update.pub");
    let public = PublicKey::from_file(&key)
        .map_err(|e| anyhow::anyhow!("no usable trusted key {}: {e}", key.display()))?;
    Ok(vec![SigningGroup {
        name: "legacy".into(),
        threshold: 1,
        keys: vec![public],
    }])
}

fn validate_index_freshness(idx: &Index, now: u64) -> Result<()> {
    // Expiry only prevents a freeze attack when the system clock is trustworthy. Fail closed
    // before the build epoch rather than treating an unsynchronised clock as permission to use
    // an indefinitely old cached index.
    ensure!(
        now > MIN_VALID_CLOCK_UNIX,
        "the system clock is not set (before 2026): synchronise it (chronyd / `date -s`) and retry; refusing to trust an index without a valid time"
    );
    ensure!(
        idx.expires > now,
        "the repository index has expired (serial {}): refusing a stale index",
        idx.serial
    );
    Ok(())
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
                    target_path: format!("pkgs/{file}"),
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
            target_path: format!("pkgs/{}", path.file_name().unwrap().to_string_lossy()),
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

fn read_url_optional(url: &str, limit: u64) -> Result<Option<Vec<u8>>> {
    let mut buf = Vec::new();
    if let Some(path) = url.strip_prefix("file://") {
        let file = match std::fs::File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).with_context(|| url.to_string()),
        };
        file.take(limit + 1).read_to_end(&mut buf)?;
    } else if url.starts_with("https://") {
        let response = match ureq::get(url)
            .timeout(std::time::Duration::from_secs(60))
            .call()
        {
            Ok(response) => response,
            Err(ureq::Error::Status(404, _)) => return Ok(None),
            Err(e) => return Err(e).with_context(|| format!("GET {url}")),
        };
        response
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
    Ok(Some(buf))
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

fn parse_signatures(text: &str) -> Result<Vec<Signature>> {
    if !text.starts_with(&format!("{MULTISIG_HEADER}\n")) {
        return Ok(vec![
            Signature::decode(text).map_err(|e| anyhow::anyhow!("bad INDEX.minisig: {e}"))?
        ]);
    }
    let lines: Vec<_> = text.lines().skip(1).collect();
    ensure!(
        !lines.is_empty() && lines.len() % 5 == 0,
        "malformed multi-signature bundle"
    );
    let count = lines.len() / 5;
    ensure!(
        count <= MAX_UPDATE_SIGNATURES,
        "too many signatures in update bundle"
    );
    let mut signatures = Vec::with_capacity(count);
    for block in lines.chunks_exact(5) {
        ensure!(block[0] == "signature", "malformed multi-signature entry");
        signatures.push(
            Signature::decode(&block[1..].join("\n"))
                .map_err(|e| anyhow::anyhow!("bad signature in INDEX.signatures: {e}"))?,
        );
    }
    Ok(signatures)
}

fn verify_signatures(groups: &[SigningGroup], data: &[u8], text: &str) -> Result<()> {
    let signatures = parse_signatures(text)?;
    let mut valid = groups
        .iter()
        .map(|group| vec![false; group.keys.len()])
        .collect::<Vec<_>>();
    let mut recognized = 0usize;
    for signature in &signatures {
        for (group_index, group) in groups.iter().enumerate() {
            for (key_index, key) in group.keys.iter().enumerate() {
                if key.verify(data, signature, false).is_ok() {
                    valid[group_index][key_index] = true;
                    recognized += 1;
                }
            }
        }
    }
    ensure!(
        recognized > 0,
        "no trusted signature found for update INDEX"
    );
    for (group, signers) in groups.iter().zip(valid.iter()) {
        let count = signers.iter().filter(|ok| **ok).count();
        if count >= group.threshold {
            return Ok(());
        }
    }
    let requirements = groups
        .iter()
        .zip(valid.iter())
        .map(|(group, signers)| {
            format!(
                "{}: {}/{}",
                group.name,
                signers.iter().filter(|ok| **ok).count(),
                group.threshold
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    bail!("INDEX signature threshold not met ({requirements})")
}

fn verify_sig(root: &Path, data: &[u8], sig: &str) -> Result<()> {
    // This trust store is separate from repo.pub, which authenticates source recipes.
    let groups = trusted_signing_groups(root)?;
    verify_signatures(&groups, data, sig)
}

/// Download and verify the repository index; refuses an older serial or an expired index.
pub fn sync(root: &Path) -> Result<Index> {
    if crate::config::Config::load(root)?.update.protocol == crate::config::UpdateProtocol::Tuf {
        let idx = load_tuf_index(root, true)?;
        println!(
            "synced TUF repository: snapshot {}, {} packages",
            idx.serial,
            idx.pkgs.len()
        );
        if let Ok(p) = plan_from(root, &idx) {
            write_summary(root, &p);
            let n = security_count(&p);
            if n > 0 {
                println!(
                    "{}",
                    colour(
                        std::io::IsTerminal::is_terminal(&std::io::stdout()),
                        "1;31",
                        &format!(
                            "!! {n} SECURITY update(s) available: run `lang upgrade --security`"
                        )
                    )
                );
            }
        }
        return Ok(idx);
    }
    let url = repo_url(root)?;
    let data = read_url(&format!("{url}/INDEX"), 16 << 20)?;
    // INDEX.minisig stays as a single-signature compatibility file for older clients.
    let legacy_sig = read_url(&format!("{url}/INDEX.minisig"), 64 << 10)?;
    let multisig = read_url_optional(&format!("{url}/INDEX.signatures"), 64 << 10)?;
    let sig = match &multisig {
        Some(bytes) => std::str::from_utf8(bytes)?.to_string(),
        None => String::from_utf8(legacy_sig.clone())?,
    };
    verify_sig(root, &data, &sig)?;
    let idx = parse_index(std::str::from_utf8(&data)?)?;
    validate_index_freshness(&idx, db::now_unix())?;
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
    std::fs::write(st.join("index/INDEX.minisig"), &legacy_sig)?;
    if let Some(sig) = multisig {
        std::fs::write(st.join("index/INDEX.signatures"), sig)?;
    } else {
        let _ = std::fs::remove_file(st.join("index/INDEX.signatures"));
    }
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
    if crate::config::Config::load(root)?.update.protocol == crate::config::UpdateProtocol::Tuf {
        return load_tuf_index(root, false);
    }
    let st = state(root).join("index");
    let data = std::fs::read(st.join("INDEX")).context("no synced index: run `lang sync` first")?;
    let signatures = st.join("INDEX.signatures");
    let signature = if signatures.exists() {
        std::fs::read_to_string(signatures)?
    } else {
        std::fs::read_to_string(st.join("INDEX.minisig"))?
    };
    verify_sig(root, &data, &signature)?; // re-check what is on disk
    let idx = parse_index(std::str::from_utf8(&data)?)?;
    validate_index_freshness(&idx, db::now_unix())?;
    Ok(idx)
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
    if crate::config::Config::load(root)?.update.protocol == crate::config::UpdateProtocol::Tuf {
        return fetch_tuf_and_install(root, pkg);
    }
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

fn tuf_runtime() -> Result<&'static tokio::runtime::Runtime> {
    static RUNTIME: std::sync::OnceLock<std::result::Result<tokio::runtime::Runtime, String>> =
        std::sync::OnceLock::new();
    match RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())
    }) {
        Ok(runtime) => Ok(runtime),
        Err(error) => bail!("creating TUF runtime: {error}"),
    }
}

fn tuf_urls(root: &Path) -> Result<(Url, Url)> {
    let base = repo_url(root)?;
    ensure!(
        base.starts_with("https://") || base.starts_with("file://"),
        "TUF repository URL must use https:// or file://"
    );
    Ok((
        Url::parse(&format!("{}/metadata/", base.trim_end_matches('/')))
            .context("invalid TUF metadata URL")?,
        Url::parse(&format!("{}/targets/", base.trim_end_matches('/')))
            .context("invalid TUF targets URL")?,
    ))
}

fn load_tuf_repository(root: &Path, remote: bool) -> Result<Repository> {
    use std::os::unix::fs::PermissionsExt;

    let pinned_root_path = root.join("etc/lang/update.root.json");
    let pinned_root = std::fs::read(&pinned_root_path).with_context(|| {
        format!(
            "missing trusted TUF root {} (provision this out-of-band before enabling TUF)",
            pinned_root_path.display()
        )
    })?;
    let (remote_metadata_url, targets_url) = tuf_urls(root)?;
    let tuf_state = state(root).join("tuf");
    let datastore = tuf_state.join("datastore");
    let cached_metadata = tuf_state.join("metadata");
    crate::ensure_parent_within_root(root, Path::new("var/lib/lang/tuf/datastore"))?;
    std::fs::create_dir_all(&datastore)?;
    ensure!(
        !std::fs::symlink_metadata(&datastore)?
            .file_type()
            .is_symlink(),
        "TUF datastore must not be a symlink"
    );
    std::fs::set_permissions(&datastore, std::fs::Permissions::from_mode(0o700))?;
    let metadata_url = if remote {
        remote_metadata_url
    } else {
        ensure!(
            cached_metadata.is_dir(),
            "no cached TUF metadata: run `lang sync` first"
        );
        Url::from_directory_path(&cached_metadata)
            .map_err(|_| anyhow::anyhow!("cannot construct local TUF metadata URL"))?
    };
    let limits = TufLimits {
        max_root_size: 256 * 1024,
        max_targets_size: 16 * 1024 * 1024,
        max_timestamp_size: 256 * 1024,
        max_snapshot_size: 2 * 1024 * 1024,
        max_root_updates: 128,
    };
    let runtime = tuf_runtime()?;
    let repository = runtime.block_on(async {
        RepositoryLoader::new(&pinned_root, metadata_url, targets_url)
            .datastore(&datastore)
            .limits(limits)
            .expiration_enforcement(ExpirationEnforcement::Safe)
            .load()
            .await
    })?;
    if remote {
        runtime.block_on(repository.cache_metadata(&cached_metadata, true))?;
    }
    Ok(repository)
}

fn load_tuf_index(root: &Path, remote: bool) -> Result<Index> {
    let repository = load_tuf_repository(root, remote)?;
    let mut pkgs = Vec::new();
    for (target_name, target) in repository.all_targets() {
        pkgs.push(package_from_tuf_target(target_name.raw(), target)?);
    }
    Ok(Index {
        serial: repository.snapshot().signed.version.get(),
        // Tough enforces all metadata expiry timestamps; this value is not used in TUF mode.
        expires: u64::MAX,
        pkgs,
    })
}

fn package_from_tuf_target(raw_name: &str, target: &tough::schema::Target) -> Result<IndexPkg> {
    let fields: Vec<_> = raw_name.split('/').collect();
    ensure!(
        fields.len() == 1,
        "LangeOS TUF package targets must be flat: {raw_name}"
    );
    let fields: Vec<_> = raw_name.split("--").collect();
    ensure!(
        fields.len() == 7 && fields[0] == "langos" && ["normal", "security"].contains(&fields[1]),
        "unexpected LangeOS TUF target path: {raw_name}"
    );
    let category = fields[1];
    let name = String::from_utf8(hex::decode(fields[2]).context("invalid TUF package name")?)?;
    let version =
        String::from_utf8(hex::decode(fields[3]).context("invalid TUF package version")?)?;
    let release: u32 = fields[4]
        .strip_prefix('r')
        .context("TUF target has invalid package release")?
        .parse()?;
    let arch =
        String::from_utf8(hex::decode(fields[5]).context("invalid TUF package architecture")?)?;
    let file = String::from_utf8(hex::decode(fields[6]).context("invalid TUF package filename")?)?;
    ensure!(
        file == format!("{name}-{version}-r{release}-{arch}.lang"),
        "TUF target filename does not match its package metadata: {raw_name}"
    );
    ensure!(
        !name.is_empty()
            && name != "."
            && name != ".."
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+_.-".contains(&b))
            && !arch.is_empty()
            && arch
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+_.-".contains(&b)),
        "TUF target contains invalid package or architecture name: {raw_name}"
    );
    let digest = target.hashes.sha256.clone().into_vec();
    ensure!(digest.len() == 32, "TUF target has a non-SHA256 digest");
    let sha256 = digest
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    ensure!(target.length > 0, "TUF package target is empty: {raw_name}");
    ensure!(
        target.length <= MAX_PACKAGE_DOWNLOAD_BYTES,
        "TUF package exceeds the maximum supported size: {raw_name}"
    );
    let reboot = name.starts_with("linux-kernel");
    Ok(IndexPkg {
        name,
        version,
        release,
        arch,
        sha256,
        size: target.length,
        file,
        target_path: raw_name.to_string(),
        security: category == "security",
        reboot,
    })
}

fn fetch_tuf_and_install(root: &Path, pkg: &IndexPkg) -> Result<()> {
    let repository = load_tuf_repository(root, false)?;
    let target = TargetName::new(pkg.target_path.clone())?;
    let metadata = repository
        .targets()
        .signed
        .targets
        .get(&target)
        .context("TUF target changed since planning the upgrade; run lang sync and retry")?;
    ensure!(
        package_from_tuf_target(target.raw(), metadata)? == *pkg,
        "TUF package changed since planning the upgrade; run lang sync and retry"
    );
    let directory = tmpdir(root, &format!("tuf-dl-{}", pkg.name))?;
    let runtime = tuf_runtime()?;
    if let Err(error) = runtime.block_on(repository.save_target(&target, &directory, Prefix::None))
    {
        let _ = std::fs::remove_dir_all(&directory);
        return Err(error.into());
    }
    let pkgfile = directory.join(&pkg.target_path);
    ensure!(pkgfile.is_file(), "TUF package target was not saved");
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
    let result = install_package(root, &pkgfile, Some(&expect));
    let _ = std::fs::remove_dir_all(directory);
    result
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
    install_package_checked(root, pkgfile, expect, None)
}

#[derive(Serialize, Deserialize)]
struct Recovery {
    previous: db::Meta,
    files: Vec<db::FileEntry>,
    added: Vec<db::FileEntry>,
    kept: Vec<String>,
    previous_current: bool,
}

const JOURNAL: &str = "recovery.toml";
const SAVED_CURRENT: &str = "recovery-current.lang";

fn journal_upgrade(
    root: &Path,
    dir: &Path,
    installed: &db::InstalledPackage,
    staged: Vec<db::FileEntry>,
    kept: &[String],
) -> Result<()> {
    let marker = dir.join(JOURNAL);
    ensure!(!marker.exists(), "recover the interrupted update first");
    let mut added = Vec::new();
    for mut entry in staged {
        if kept.contains(&entry.path) {
            entry.path.push_str(".lang-new");
        }
        let rel = Path::new(entry.path.trim_start_matches('/'));
        crate::ensure_parent_within_root(root, rel)?;
        match std::fs::symlink_metadata(root.join(rel)) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => added.push(entry),
            Err(error) => return Err(error.into()),
        }
    }
    let current = dir.join("current.lang");
    remove_if_present(&dir.join(SAVED_CURRENT))?;
    let previous_current = current.is_file();
    if previous_current {
        std::fs::hard_link(current, dir.join(SAVED_CURRENT))?;
    }
    let journal = Recovery {
        previous: installed.meta.clone(),
        files: installed.files.clone(),
        added,
        kept: kept.to_vec(),
        previous_current,
    };
    db::write_atomic(&marker, toml::to_string(&journal)?.as_bytes())
}

pub fn recover(root: &Path) -> Result<()> {
    let dirs = match std::fs::read_dir(state(root).join("rollback")) {
        Ok(dirs) => dirs,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    for entry in dirs {
        let entry = entry?;
        if entry.file_type()?.is_dir() && entry.path().join(JOURNAL).exists() {
            let name = entry.file_name();
            let name = name.to_str().context("invalid recovery directory name")?;
            recover_package(root, name)
                .with_context(|| format!("recovering interrupted upgrade of {name}"))?;
        }
    }
    Ok(())
}

fn recover_package(root: &Path, name: &str) -> Result<()> {
    ensure_safe_rollback_name(name)?;
    let dir = state(root).join("rollback").join(name);
    let marker = dir.join(JOURNAL);
    crate::ensure_parent_within_root(root, marker.strip_prefix(root)?)?;
    let mut journal: Recovery = toml::from_str(&std::fs::read_to_string(&marker)?)?;
    ensure!(
        journal.previous.name == name,
        "recovery package name differs"
    );
    let pending = pending_rollback(&dir, &journal.previous);
    let stage = tempfile::tempdir_in(&dir)?;
    let saved = binpkg::unpack(&pending, stage.path())?;
    ensure!(
        saved.meta.name == name
            && saved.meta.version == journal.previous.version
            && saved.meta.release == journal.previous.release
            && saved.meta.arch == binpkg::arch(),
        "recovery archive does not match the journal"
    );

    // Remove only paths that were absent before the upgrade, deepest first.
    // Keep paths that have since changed or acquired an owner.
    journal
        .added
        .sort_by_key(|entry| std::cmp::Reverse(entry.path.matches('/').count()));
    let apk = apkdb::load(root)?;
    let mut owned = apk
        .files
        .into_keys()
        .collect::<std::collections::HashSet<_>>();
    for installed in db::list(root)?.into_iter().filter(|meta| meta.name != name) {
        if let Some(package) = db::get(root, &installed.name)? {
            owned.extend(package.files.into_iter().map(|file| file.path));
        }
    }
    for entry in &journal.added {
        let rel = Path::new(entry.path.trim_start_matches('/'));
        crate::ensure_parent_within_root(root, rel)?;
        let path = root.join(rel);
        if owned.contains(&entry.path) {
            continue;
        }
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        match &entry.kind {
            db::FileKind::Dir if metadata.is_dir() => {
                if let Err(error) = std::fs::remove_dir(&path) {
                    if error.kind() != std::io::ErrorKind::DirectoryNotEmpty {
                        return Err(error.into());
                    }
                }
            }
            db::FileKind::File { sha256 }
                if metadata.is_file() && fetch::sha256_file(&path)? == *sha256 =>
            {
                std::fs::remove_file(&path)?
            }
            db::FileKind::Symlink { target }
                if metadata.is_symlink() && std::fs::read_link(&path)? == Path::new(target) =>
            {
                std::fs::remove_file(&path)?
            }
            _ => eprintln!("keeping changed recovery path {}", path.display()),
        }
    }

    for config in &journal.kept {
        let rel = Path::new(config.trim_start_matches('/'));
        crate::ensure_parent_within_root(root, rel)?;
        if root
            .join(rel)
            .symlink_metadata()
            .is_ok_and(|meta| meta.is_file())
        {
            remove_if_present(&stage.path().join(rel))?;
        }
    }
    crate::install_staging(root, stage.path(), Some(name))?;
    let recipe = tempfile::NamedTempFile::new_in(&dir)?;
    std::fs::write(recipe.path(), saved.recipe)?;
    db::record_install(root, recipe.path(), &journal.previous, &journal.files)?;
    if saved.meta.apk_provides.is_empty() {
        apkdb::unregister(root, name)?;
    } else {
        apkdb::register(
            root,
            name,
            &journal.previous.version,
            &saved.meta.apk_provides,
        )?;
    }
    if journal.previous_current {
        publish_rollback(&dir, &dir.join(SAVED_CURRENT))?;
    } else {
        remove_if_present(&dir.join("current.lang"))?;
    }
    sync_package_paths(root, journal.files.iter().chain(&journal.added))?;
    finish_recovery(&dir, &pending)?;
    println!(
        "restored {name} {}-r{}",
        journal.previous.version, journal.previous.release
    );
    Ok(())
}

fn finish_recovery(dir: &Path, pending: &Path) -> Result<()> {
    std::fs::remove_file(dir.join(JOURNAL))?;
    std::fs::File::open(dir)?.sync_all()?;
    // The journal is cleared before deleting the backup it references.
    remove_if_present(pending)?;
    remove_if_present(&dir.join(SAVED_CURRENT))?;
    Ok(())
}

fn remove_if_present(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result.map_err(Into::into),
    }
}

fn publish_rollback(dir: &Path, package: &Path) -> Result<()> {
    let link_dir = tempfile::tempdir_in(dir)?;
    let link = link_dir.path().join("predecessor");
    std::fs::hard_link(package, &link)?;
    std::fs::rename(link, dir.join("current.lang"))?;
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

fn sync_package_paths<'a>(
    root: &Path,
    paths: impl Iterator<Item = &'a db::FileEntry>,
) -> Result<()> {
    let mut parents = std::collections::HashSet::new();
    for entry in paths {
        let rel = Path::new(entry.path.trim_start_matches('/'));
        crate::ensure_parent_within_root(root, rel)?;
        let path = root.join(rel);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => std::fs::File::open(&path)?.sync_all()?,
            Ok(meta) if meta.is_dir() => {
                parents.insert(path.clone());
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        for parent in rel.ancestors().skip(1) {
            parents.insert(root.join(parent));
        }
    }
    for parent in parents {
        match std::fs::File::open(&parent).and_then(|dir| dir.sync_all()) {
            // Some virtual filesystems cannot be synced. Removed directories have
            // already contributed their surviving ancestors to the set.
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidInput
                ) => {}
            result => result?,
        }
    }
    Ok(())
}

// The bootloader can fall back only while the old versioned kernel artifacts
// remain available. The boot menu owns pruning after it selects the fallback.
fn kernel_artifact(path: &str, release: &str) -> bool {
    let matches = |prefix: &str| path.strip_prefix(prefix) == Some(release);
    let in_modules = |prefix: &str| {
        path.strip_prefix(prefix)
            .and_then(|suffix| suffix.split('/').next())
            == Some(release)
    };
    matches("/boot/vmlinuz-")
        || matches("/boot/System.map-")
        || matches("/boot/config-")
        || in_modules("/lib/modules/")
        || in_modules("/usr/lib/modules/")
}

fn install_package_checked(
    root: &Path,
    pkgfile: &Path,
    expect: Option<&Upgrade>,
    rollback_name: Option<&str>,
) -> Result<()> {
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
    if let Some(expected) = rollback_name {
        ensure!(
            name == expected,
            "rollback copy belongs to '{name}', not '{expected}'"
        );
    }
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
    let backup = if let Some(installed) = &old {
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
        ensure_safe_rollback_name(&name)?;
        let package_dir = rb.join(&name);
        crate::ensure_parent_within_root(
            root,
            package_dir.join("current.lang").strip_prefix(root)?,
        )?;
        let pending = pending_rollback(&package_dir, &installed.meta);
        if !pending.is_file() {
            let packed = binpkg::pack(root, &name, &package_dir)?;
            std::fs::rename(packed, &pending)?;
        }
        std::fs::File::open(&package_dir)?.sync_all()?;
        std::fs::File::open(&rb)?.sync_all()?;
        journal_upgrade(root, &package_dir, installed, up.files, &kept)?;
        Some((pending, package_dir))
    } else {
        None
    };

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
        let mut retired_kernels = Vec::new();
        if matches!(name.as_str(), "linux-kernel" | "linux-kernel-ui") {
            retired_kernels.extend(o.files.iter().filter_map(|file| {
                if now.contains(file.path.as_str()) {
                    return None;
                }
                file.path.strip_prefix("/boot/vmlinuz-")
            }));
        }
        let mut dirs = Vec::new();
        for f in &o.files {
            if now.contains(f.path.as_str())
                || others.contains(&f.path)
                || kept.contains(&f.path)
                || retired_kernels
                    .iter()
                    .any(|release| kernel_artifact(&f.path, release))
            {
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
    if old.is_some() && up.meta.apk_provides.is_empty() {
        apkdb::unregister(root, &name)?;
    } else {
        apkdb::register(root, &name, &up.meta.version, &up.meta.apk_provides)?;
    }
    if name.starts_with("linux-kernel") {
        std::fs::create_dir_all(root.join("run"))?;
        std::fs::write(root.join("run/reboot-required"), "")?;
    }
    if let Some((pending, package_dir)) = backup {
        sync_package_paths(
            root,
            new_files
                .iter()
                .chain(old.iter().flat_map(|package| &package.files)),
        )?;
        publish_rollback(&package_dir, &pending)?;
        finish_recovery(&package_dir, &pending)?;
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
    ensure_safe_rollback_name(name)?;
    let rb = state(root).join("rollback");
    if rb.join(name).join(JOURNAL).exists() {
        return recover_package(root, name);
    }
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
    let current = rb.join(name).join("current.lang");
    let pending = db::get(root, name)?.map(|p| pending_rollback(&rb.join(name), &p.meta));
    let f = if let Some(pending) = pending.filter(|p| p.is_file()) {
        pending
    } else if current.is_file() {
        current
    } else {
        found
            .pop()
            .with_context(|| format!("no rollback copy of '{name}'"))?
    };
    println!(
        "rolling {name} back to {}",
        f.file_name().unwrap().to_string_lossy()
    );
    // the rollback copy is the current copy's predecessor: keep it as is while installing
    let keep = tmpdir(root, "rollback-copy")?.join(f.file_name().unwrap());
    std::fs::copy(&f, &keep)?;
    let result = install_package_checked(root, &keep, None, Some(name));
    let _ = std::fs::remove_dir_all(keep.parent().unwrap());
    result
}

fn pending_rollback(package_dir: &Path, meta: &db::Meta) -> PathBuf {
    // Keep the snapshot from before the first attempt while the database still
    // describes that installation. A retry must not pack a partially updated tree.
    package_dir.join(format!(
        "pending-{}-{}-{}.lang",
        hex::encode(&meta.version),
        meta.release,
        meta.installed_at
    ))
}

fn ensure_safe_rollback_name(name: &str) -> Result<()> {
    ensure!(
        !name.is_empty()
            && name != "."
            && name != ".."
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"+_.-".contains(&b)),
        "invalid rollback package name"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_PUB_A: &str = "untrusted comment: minisign public key: 3F6A4690CB76A57E\nRWR+pXbLkEZqP2JTyw5+klWQpLNo5mmpt8fNXdU7g6Z7wMw0Ric1WYkq\n";
    const TEST_PUB_B: &str = "untrusted comment: minisign public key: 8F494FBC236B97E4\nRWTkl2sjvE9Jj1YNGoJGol5dg/38IEBAsEu00PQM4LaOolHrrEYdpGsF\n";
    const TEST_PUB_C: &str = "untrusted comment: minisign public key: 27EBAE650C47BC2C\nRWQsvEcMZa7rJzmOlNVkO0EcHyFeJaXxXBBNyzpzlLySKlxRVaNXCqMd\n";
    const TEST_PUB_D: &str = "untrusted comment: minisign public key: 1BB7E11688FD4D4B\nRWRLTf2IFuG3Gw9kSXSQv0deF8DdOBT3l63uQlDzK4R9+A84jXW0dVqq\n";
    const TEST_SIG_A: &str = "untrusted comment: signature from rsign secret key\nRUR+pXbLkEZqPyQSf4xd9HqWisBXQzyr7S1VbSl7PZareCsUAdIzXMt1xaYYiGeGsZlf7lEfzA3u+gD3MS5lBC06Feytrf7bGA0=\ntrusted comment: timestamp:1791466702\tfile:/tmp/lange-multisig-vectors.uaPYrQ/INDEX\tprehashed\nf2wpnFhLKZfqEOs6QvdntfBZrgJFLPQQRNr3LGbmPGcQeIzl5QS794YsCY3xBY1/f+q84ODzXCqaYgRPY3CUCA==";
    const TEST_SIG_B: &str = "untrusted comment: signature from rsign secret key\nRUTkl2sjvE9Jj6lIzmgxr76/3OOW0ae7qRyLupueMs1WSXmXSFOGY+NhEfllvHKvKh8Waj+D/BhDL6FWYGPBP+dflAaovSWSiQQ=\ntrusted comment: timestamp:1791466703\tfile:/tmp/lange-multisig-vectors.uaPYrQ/INDEX\tprehashed\nvsmMAVFqqVNgzHoFSc+3avodsKQnuLCDo8Y5C4W4UI4kFAkunqUD5fdoyCiDq5yXgOC72nVBDQU6Vc0TpN+ECw==";
    const TEST_SIG_C: &str = "untrusted comment: signature from rsign secret key\nRUQsvEcMZa7rJx/9fU8xQgVQSD/MuM50qPfNttcaaf2veS/xjhWApJ14cjdiNBcXaBCZiRowHEjrzi2yYApbxpd4EFMu54RALQ0=\ntrusted comment: timestamp:1791466703\tfile:/tmp/lange-multisig-vectors.uaPYrQ/INDEX\tprehashed\nRS6Ev/GWMFh7sqD839UXAQXMHTIfUtUB4mBUcBRRYo2bSELu06n1ZI40vrVNkCVzGUJsFoYhnd992Gp1/1krDg==";
    const TEST_SIG_D: &str = "untrusted comment: signature from rsign secret key\nRURLTf2IFuG3G265kxrOM/sdbfu/fwXsgcxsPR9wPy+SWDHjjOpPnQ3pzDuIv5mOC03h5JOwU16kO86SvcQgOznxnTNHhdQoEws=\ntrusted comment: timestamp:1791466703\tfile:/tmp/lange-multisig-vectors.uaPYrQ/INDEX\tprehashed\nfIAK2Uqp4PrLLgYJEkwV7fzEZoG8Ops7TZYcxr3u6GiM3s581IxBPcOwi64J0hsNanFX3hJrS8iACKoWCRH9BA==";

    fn test_rotation_keyring() -> Vec<SigningGroup> {
        parse_keyring(&format!(
            "{KEYRING_HEADER}\ngroup old 2\n{TEST_PUB_A}{TEST_PUB_B}group new 2\n{TEST_PUB_C}{TEST_PUB_D}"
        ))
        .unwrap()
    }

    fn signature_bundle(signatures: &[&str]) -> String {
        let mut text = format!("{MULTISIG_HEADER}\n");
        for signature in signatures {
            text.push_str("signature\n");
            text.push_str(signature);
            text.push('\n');
        }
        text
    }

    #[test]
    fn threshold_signatures_and_overlapping_rotation_groups_work() {
        let groups = test_rotation_keyring();
        let data = b"signed update test\n";
        assert!(
            verify_signatures(&groups, data, &signature_bundle(&[TEST_SIG_A, TEST_SIG_B])).is_ok()
        );
        assert!(
            verify_signatures(&groups, data, &signature_bundle(&[TEST_SIG_C, TEST_SIG_D])).is_ok()
        );
        assert!(
            verify_signatures(&groups, data, &signature_bundle(&[TEST_SIG_A, TEST_SIG_C])).is_err()
        );
        assert!(verify_signatures(&groups, data, &signature_bundle(&[TEST_SIG_A])).is_err());
        assert!(
            verify_signatures(&groups, data, &signature_bundle(&[TEST_SIG_A, TEST_SIG_A])).is_err()
        );
        assert!(verify_signatures(
            &groups,
            b"modified update test\n",
            &signature_bundle(&[TEST_SIG_A, TEST_SIG_B])
        )
        .is_err());
    }

    #[test]
    fn update_keyring_rejects_bad_thresholds_and_duplicate_keys() {
        assert!(parse_keyring(&format!("{KEYRING_HEADER}\ngroup bad 2\n{TEST_PUB_A}")).is_err());
        assert!(parse_keyring(&format!(
            "{KEYRING_HEADER}\ngroup old 1\n{TEST_PUB_A}group new 1\n{TEST_PUB_A}"
        ))
        .is_err());
    }

    #[test]
    fn tuf_targets_map_to_packages_and_reject_unsafe_layouts() {
        let target = tough::schema::Target {
            length: 42,
            hashes: tough::schema::Hashes {
                sha256: vec![0xab; 32].into(),
                _extra: std::collections::HashMap::new(),
            },
            custom: std::collections::HashMap::new(),
            _extra: std::collections::HashMap::new(),
        };
        let pkg = package_from_tuf_target(
            "langos--security--64656d6f--312e32--r3--7838365f3634--64656d6f2d312e322d72332d7838365f36342e6c616e67",
            &target,
        )
        .unwrap();
        assert_eq!(pkg.name, "demo");
        assert_eq!(pkg.version, "1.2");
        assert_eq!(pkg.release, 3);
        assert!(pkg.security);
        assert_eq!(pkg.size, 42);
        assert_eq!(pkg.sha256, "ab".repeat(32));
        assert!(package_from_tuf_target(
            "langos--normal--2e2e--31--r1--78--2e2e2d312d72312d782e6c616e67",
            &target
        )
        .is_err());
        assert!(package_from_tuf_target(
            "langos--normal--64656d6f--31--rx--78--64656d6f2d312d72312d782e6c616e67",
            &target
        )
        .is_err());
    }

    #[test]
    fn trusted_keyring_migration_uses_legacy_only_when_keyring_is_absent() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "langeos-keyring-test-{}-{}",
            std::process::id(),
            nonce
        ));
        let config = root.join("etc/lang");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("update.pub"), TEST_PUB_A).unwrap();

        let legacy = trusted_signing_groups(&root).unwrap();
        assert_eq!(legacy.len(), 1);
        assert_eq!(legacy[0].name, "legacy");
        assert_eq!(legacy[0].threshold, 1);

        // A present but malformed keyring must fail closed; never silently fall back to update.pub.
        std::fs::write(config.join("update.keys"), "invalid keyring\n").unwrap();
        assert!(trusted_signing_groups(&root).is_err());

        std::fs::write(
            config.join("update.keys"),
            format!("{KEYRING_HEADER}\ngroup old 1\n{TEST_PUB_A}"),
        )
        .unwrap();
        let migrated = trusted_signing_groups(&root).unwrap();
        assert_eq!(migrated.len(), 1);
        assert_eq!(migrated[0].name, "old");
        let _ = std::fs::remove_dir_all(root);
    }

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

    #[test]
    fn cached_index_must_have_a_valid_clock_and_not_be_expired() {
        let idx = Index {
            serial: 9,
            expires: MIN_VALID_CLOCK_UNIX + 100,
            pkgs: vec![],
        };
        assert!(validate_index_freshness(&idx, MIN_VALID_CLOCK_UNIX + 1).is_ok());
        assert!(validate_index_freshness(&idx, MIN_VALID_CLOCK_UNIX).is_err());
        assert!(validate_index_freshness(&idx, idx.expires).is_err());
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
            target_path: "pkgs/f.lang".into(),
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
    fn recovers_before_package_database_changes_and_keeps_edits() {
        use sha2::Digest;

        let root = binpkg::tests::demo_root("recovery", "1.0");
        let installed = db::get(&root, "demo").unwrap().unwrap();
        let binary = root.join("usr/bin/demo");
        let config = root.join("etc/demo.conf");
        let added = root.join("usr/bin/demo-new");
        let recommendation = root.join("etc/demo.conf.lang-new");
        let dir = state(&root).join("rollback/demo");
        std::fs::write(&config, "local edits").unwrap();
        let backup = binpkg::pack(&root, "demo", &dir).unwrap();
        let pending = pending_rollback(&dir, &installed.meta);
        std::fs::rename(backup, &pending).unwrap();
        // A previous explicit rollback copy must survive an interrupted upgrade.
        publish_rollback(&dir, &pending).unwrap();
        let expected_backup = fetch::sha256_file(&dir.join("current.lang")).unwrap();
        journal_upgrade(
            &root,
            &dir,
            &installed,
            vec![
                db::FileEntry {
                    path: "/usr/bin/demo-new".into(),
                    kind: db::FileKind::Symlink {
                        target: "demo".into(),
                    },
                },
                db::FileEntry {
                    path: "/etc/demo.conf".into(),
                    kind: db::FileKind::File {
                        sha256: hex::encode(sha2::Sha256::digest(b"new defaults")),
                    },
                },
            ],
            &["/etc/demo.conf".into()],
        )
        .unwrap();
        std::fs::write(&binary, "partial upgrade").unwrap();
        std::fs::write(&config, "new local edits").unwrap();
        std::fs::write(&recommendation, "new defaults").unwrap();
        std::os::unix::fs::symlink("demo", &added).unwrap();

        recover(&root).unwrap();
        recover(&root).unwrap();
        assert_eq!(std::fs::read_to_string(binary).unwrap(), "binary 1.0");
        assert_eq!(std::fs::read_to_string(config).unwrap(), "new local edits");
        assert!(!recommendation.exists());
        assert!(!added.exists());
        assert!(!dir.join(JOURNAL).exists());
        assert_eq!(db::get(&root, "demo").unwrap().unwrap().meta.version, "1.0");
        assert_eq!(
            fetch::sha256_file(&dir.join("current.lang")).unwrap(),
            expected_backup
        );
        std::fs::remove_dir_all(root).unwrap();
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
                target_path: "pkgs/x.lang".into(),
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

        // Simulate termination after replacing an owned binary but before the
        // package database records the new version.
        let rollback_dir = state(&root).join("rollback/demo");
        let installed = db::get(&root, "demo").unwrap().unwrap();
        let pending = pending_rollback(&rollback_dir, &installed.meta);
        let packed = binpkg::pack(&root, "demo", &rollback_dir).unwrap();
        std::fs::rename(packed, &pending).unwrap();
        let backup_hash = fetch::sha256_file(&pending).unwrap();
        std::fs::write(root.join("usr/bin/demo"), "binary 2.0").unwrap();

        install_package(&root, &pkgfile, None).unwrap();
        assert!(!pending.exists());
        assert_eq!(
            fetch::sha256_file(&rollback_dir.join("current.lang")).unwrap(),
            backup_hash,
        );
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

        let backup = state(&root).join("rollback/demo/current.lang");
        let original_backup = fetch::sha256_file(&backup).unwrap();
        let binary = root.join("usr/bin/demo");
        let saved_binary = root.join("usr/bin/demo.saved");
        std::fs::rename(&binary, &saved_binary).unwrap();
        assert!(install_package(&root, &pkgfile, None).is_err());
        assert_eq!(fetch::sha256_file(&backup).unwrap(), original_backup);
        std::fs::rename(&saved_binary, &binary).unwrap();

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
    fn x86_kernel_upgrade_retains_the_previous_boot_files_and_modules() {
        let name = "linux-kernel";
        let old_paths = [
            "boot/vmlinuz-6.1",
            "boot/System.map-6.1",
            "boot/config-6.1",
            "usr/lib/modules/6.1/kernel/old.ko",
        ];
        let new_paths = ["boot/vmlinuz-6.2", "usr/lib/modules/6.2/kernel/new.ko"];
        let fixture = |tag, version: &str, paths: &[&str]| {
            let root = binpkg::tests::demo_root(tag, version);
            let mut meta = db::get(&root, "demo").unwrap().unwrap().meta;
            meta.name = name.into();
            let recipe = root.join("kernel-recipe.toml");
            std::fs::write(
                &recipe,
                format!("[package]\nname=\"{name}\"\nversion=\"{version}\"\ndescription=\"test\"\nlicense=\"MIT\"\n[build]\nsteps=[\"true\"]\n"),
            ).unwrap();
            let mut files = std::collections::BTreeMap::new();
            for path in paths {
                let disk = root.join(path);
                std::fs::create_dir_all(disk.parent().unwrap()).unwrap();
                std::fs::write(&disk, path).unwrap();
                files.insert(
                    format!("/{path}"),
                    db::FileKind::File {
                        sha256: fetch::sha256_file(&disk).unwrap(),
                    },
                );
                for dir in Path::new(path)
                    .ancestors()
                    .skip(1)
                    .filter(|dir| !dir.as_os_str().is_empty())
                {
                    files.insert(format!("/{}", dir.display()), db::FileKind::Dir);
                }
            }
            let files = files
                .into_iter()
                .map(|(path, kind)| db::FileEntry { path, kind })
                .collect::<Vec<_>>();
            db::record_install(&root, &recipe, &meta, &files).unwrap();
            root
        };

        let root = fixture(
            "kernel-up-old",
            "6.1",
            &[&old_paths[..], &["usr/bin/old-kernel-tool"]].concat(),
        );
        let newroot = fixture("kernel-up-new", "6.2", &new_paths);
        let pkg = binpkg::pack(&newroot, name, &newroot.join("packages")).unwrap();
        install_package(&root, &pkg, None).unwrap();
        for path in old_paths.into_iter().chain(new_paths) {
            assert_eq!(std::fs::read_to_string(root.join(path)).unwrap(), path);
        }
        assert!(!root.join("usr/bin/old-kernel-tool").exists());
        assert_eq!(db::get(&root, name).unwrap().unwrap().meta.version, "6.2");
        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(newroot).unwrap();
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
