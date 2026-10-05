//! Signed repository index (spec §3.7). `INDEX` lists `<sha256>  <pkg>/recipe.toml`
//! for every recipe; `INDEX.minisig` is its minisign signature (made offline with
//! `minisign -S`/`rsign sign`). When <root>/etc/lang/repo.pub exists, an install or
//! sync is refused unless the signature is valid and every recipe matches its hash.

use crate::fetch::sha256_file;
use anyhow::{bail, Context, Result};
use minisign_verify::{PublicKey, Signature};
use std::path::Path;

fn recipes(repo: &Path) -> Result<Vec<(String, std::path::PathBuf)>> {
    let mut v = Vec::new();
    for entry in std::fs::read_dir(repo)? {
        let dir = entry?.path();
        if dir.join("recipe.toml").exists() {
            let name = dir.file_name().unwrap().to_string_lossy().into_owned();
            v.push((name, dir.join("recipe.toml")));
        }
    }
    v.sort();
    Ok(v)
}

/// Text of the INDEX for `repo`, ready to be signed.
pub fn generate(repo: &Path) -> Result<String> {
    let mut out = String::new();
    for (name, path) in recipes(repo)? {
        out.push_str(&format!("{}  {}/recipe.toml\n", sha256_file(&path)?, name));
    }
    Ok(out)
}

/// Ok(true) = verified, Ok(false) = no key configured (unsigned allowed), Err = reject.
pub fn verify(root: &Path, repo: &Path) -> Result<bool> {
    let key = root.join("etc/lang/repo.pub");
    if !key.exists() {
        return Ok(false);
    }
    let pk = PublicKey::from_file(&key).map_err(|e| anyhow::anyhow!("bad public key {}: {e}", key.display()))?;
    let index = std::fs::read(repo.join("INDEX")).context("repo has a trusted key but no INDEX")?;
    let sig = Signature::from_file(repo.join("INDEX.minisig")).map_err(|e| anyhow::anyhow!("bad INDEX.minisig: {e}"))?;
    pk.verify(&index, &sig, false)
        .map_err(|e| anyhow::anyhow!("INDEX signature invalid: {e}"))?;
    check_hashes(&String::from_utf8(index)?, repo)?;
    Ok(true)
}

fn check_hashes(index: &str, repo: &Path) -> Result<()> {
    let signed: std::collections::HashMap<&str, &str> = index
        .lines()
        .filter_map(|l| l.split_once("  "))
        .map(|(h, p)| (p, h))
        .collect();
    for (name, path) in recipes(repo)? {
        let key = format!("{name}/recipe.toml");
        match signed.get(key.as_str()) {
            None => bail!("{key} is not listed in the signed INDEX"),
            Some(h) if *h != sha256_file(&path)? => bail!("{key} does not match the signed INDEX"),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn rejects_unlisted_and_modified_recipes() {
        let d = std::env::temp_dir().join(format!("lang-idx-{}", std::process::id()));
        std::fs::create_dir_all(d.join("a")).unwrap();
        std::fs::write(d.join("a/recipe.toml"), "x").unwrap();
        let idx = super::generate(&d).unwrap();
        assert!(super::check_hashes(&idx, &d).is_ok());
        std::fs::write(d.join("a/recipe.toml"), "y").unwrap();
        assert!(super::check_hashes(&idx, &d).is_err());
        std::fs::create_dir_all(d.join("b")).unwrap();
        std::fs::write(d.join("b/recipe.toml"), "x").unwrap();
        assert!(super::check_hashes(&idx, &d).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
