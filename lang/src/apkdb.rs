//! View of the apk database (<root>/lib/apk/db/installed, spec §3.8).
//! Format: blank-line separated records; `P:` name, `F:` directory, `R:` file
//! inside the last `F:` directory. lang only writes its own virtual records.

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[derive(Default)]
pub struct ApkDb {
    pub names: HashSet<String>,
    /// absolute file path ("/usr/bin/x") -> owning apk package
    pub files: HashMap<String, String>,
}

pub fn load(root: &Path) -> Result<ApkDb> {
    let path = root.join("lib/apk/db/installed");
    if !path.exists() {
        return Ok(ApkDb::default());
    }
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("reading apk db {}", path.display()))?;
    Ok(parse(&text))
}

/// Marker (apk "T:" description) of stanzas written by lang, not by apk.
const MARK: &str = "T:lang-managed";

fn parse(text: &str) -> ApkDb {
    let mut db = ApkDb::default();
    for stanza in text.split("\n\n").filter(|s| !s.contains(MARK)) {
        parse_stanza(stanza, &mut db);
    }
    db
}

fn parse_stanza(text: &str, db: &mut ApkDb) {
    let (mut pkg, mut dir) = (String::new(), String::new());
    for line in text.lines() {
        if line.is_empty() {
            pkg.clear();
            dir.clear();
        } else if let Some(n) = line.strip_prefix("P:") {
            pkg = n.to_string();
            db.names.insert(pkg.clone());
        } else if let Some(d) = line.strip_prefix("F:") {
            dir = d.to_string();
        } else if let Some(f) = line.strip_prefix("R:") {
            db.files
                .insert(format!("/{}/{}", dir, f).replace("//", "/"), pkg.clone());
        }
    }
}

fn db_path(root: &Path) -> std::path::PathBuf {
    root.join("lib/apk/db/installed")
}

fn read_or_empty(path: &Path) -> Result<String> {
    match std::fs::read_to_string(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        result => result.with_context(|| format!("reading {}", path.display())),
    }
}

/// Drop every lang-written stanza for `name`, keep apk's own.
fn without(text: &str, name: &str) -> String {
    let own = format!("\nP:lang-{name}\n");
    text.split("\n\n")
        .filter(|s| !(s.contains(MARK) && format!("\n{s}").contains(&own)))
        .filter(|s| !s.trim().is_empty())
        .map(|s| format!("{}\n\n", s.trim_end()))
        .collect()
}

/// Tell apk this package is already provided (virtual stanza, no files).
pub fn register(root: &Path, name: &str, version: &str, provides: &[String]) -> Result<()> {
    if provides.is_empty() {
        return Ok(());
    }
    let _lock = crate::lock_file(root, "lib/apk/db/lock")?;
    let path = db_path(root);
    let old = read_or_empty(&path)?;
    // Own name (lang-<name>) so apk's solver never treats it as an upgradable repo
    // package; it provides <name>=<version> plus the declared so:/cmd: names.
    // apk rejects stanzas without C: (a SHA-1 in base64); hex digits are valid
    // base64, so a truncated sha256 of name-version is a stable placeholder.
    let sum: String = Sha256::digest(format!("{name}-{version}"))
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let stanza = format!(
        "C:Q1{}=\nP:lang-{name}\nV:{version}-r0\nA:x86_64\nS:0\nI:0\n{MARK}\np:{name}={version}-r0 {}\n\n",
        &sum[..27],
        provides.join(" ")
    );
    crate::db::write_atomic(&path, (without(&old, name) + &stanza).as_bytes())
        .with_context(|| format!("writing {}", path.display()))?;
    edit_world(root, name, true)
}

/// apk purges installed packages that nothing in /etc/apk/world needs.
fn edit_world(root: &Path, name: &str, add: bool) -> Result<()> {
    let path = root.join("etc/apk/world");
    let entry = format!("lang-{name}");
    let old = read_or_empty(&path)?;
    let mut lines: Vec<&str> = old.lines().filter(|l| *l != entry).collect();
    if add {
        lines.push(&entry);
    }
    std::fs::create_dir_all(path.parent().unwrap())?;
    let content = lines.iter().map(|l| format!("{l}\n")).collect::<String>();
    crate::db::write_atomic(&path, content.as_bytes())?;
    Ok(())
}

pub fn unregister(root: &Path, name: &str) -> Result<()> {
    let _lock = crate::lock_file(root, "lib/apk/db/lock")?;
    let path = db_path(root);
    let old = read_or_empty(&path)?;
    if !old.is_empty() {
        crate::db::write_atomic(&path, without(&old, name).as_bytes())?;
    }
    edit_world(root, name, false)
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_names_and_files() {
        let db = super::parse(
            "P:curl\nV:1\nF:usr/bin\nR:curl\nF:\nR:top\n\nP:zlib\nF:usr/lib\nR:libz.so\n",
        );
        assert!(db.names.contains("curl") && db.names.contains("zlib"));
        assert_eq!(db.files["/usr/bin/curl"], "curl");
        assert_eq!(db.files["/top"], "curl");
        assert_eq!(db.files["/usr/lib/libz.so"], "zlib");
    }

    #[test]
    fn lang_stanzas_are_virtual_and_removable() {
        let t = "P:jq\nV:1\n\nP:lang-musl\nT:lang-managed\np:so:libc\n\n";
        assert!(!super::parse(t).names.contains("lang-musl"));
        let out = super::without(t, "musl");
        assert!(out.contains("P:jq") && !out.contains("musl"));
    }
}
