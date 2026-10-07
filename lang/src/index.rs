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

/// Signature verification is mandatory unless an explicit local-development override is set.
pub fn verify(root: &Path, repo: &Path) -> Result<bool> {
    verify_with_policy(
        root,
        repo,
        std::env::var("LANG_ALLOW_UNSIGNED_REPO").as_deref() == Ok("1"),
    )
}

fn verify_with_policy(root: &Path, repo: &Path, allow_unsigned: bool) -> Result<bool> {
    let key = root.join("etc/lang/repo.pub");
    if !key.exists() {
        if allow_unsigned {
            return Ok(false);
        }
        bail!("no trusted recipe signing key at {}; set LANG_ALLOW_UNSIGNED_REPO=1 only for a local development repository", key.display());
    }
    let pk = PublicKey::from_file(&key)
        .map_err(|e| anyhow::anyhow!("bad public key {}: {e}", key.display()))?;
    let index = std::fs::read(repo.join("INDEX")).context("repo has a trusted key but no INDEX")?;
    let sig = Signature::from_file(repo.join("INDEX.minisig"))
        .map_err(|e| anyhow::anyhow!("bad INDEX.minisig: {e}"))?;
    pk.verify(&index, &sig, false)
        .map_err(|e| anyhow::anyhow!("INDEX signature invalid: {e}"))?;
    check_hashes(&String::from_utf8(index)?, repo)?;
    Ok(true)
}

fn check_hashes(index: &str, repo: &Path) -> Result<()> {
    let mut signed = std::collections::HashMap::<String, String>::new();
    for line in index.lines() {
        let (hash, path) = line
            .split_once("  ")
            .with_context(|| format!("bad INDEX line: {line}"))?;
        let name = path
            .strip_suffix("/recipe.toml")
            .context("INDEX path must end in /recipe.toml")?;
        anyhow::ensure!(
            !name.is_empty()
                && name != "."
                && name != ".."
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"+_.-".contains(&b)),
            "unsafe package path in INDEX: {path}"
        );
        anyhow::ensure!(
            hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
            "bad SHA-256 in INDEX: {path}"
        );
        anyhow::ensure!(
            signed
                .insert(path.to_string(), hash.to_ascii_lowercase())
                .is_none(),
            "duplicate INDEX entry: {path}"
        );
    }
    let mut actual_count = 0usize;
    for (name, path) in recipes(repo)? {
        actual_count += 1;
        let key = format!("{name}/recipe.toml");
        match signed.get(key.as_str()) {
            None => bail!("{key} is not listed in the signed INDEX"),
            Some(h) if *h != sha256_file(&path)? => {
                bail!("{key} does not match the signed INDEX")
            }
            _ => {}
        }
    }
    anyhow::ensure!(
        signed.len() == actual_count,
        "INDEX contains recipes not present in the repository"
    );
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

    #[test]
    fn rejects_duplicate_and_escaping_index_entries() {
        let d = std::env::temp_dir().join(format!("lang-idx-strict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("pkg")).unwrap();
        std::fs::write(d.join("pkg/recipe.toml"), "package").unwrap();
        let hash = super::sha256_file(&d.join("pkg/recipe.toml")).unwrap();
        let line = format!("{hash}  pkg/recipe.toml\n");
        assert!(super::check_hashes(&(line.clone() + &line), &d).is_err());
        assert!(super::check_hashes(&format!("{hash}  ../recipe.toml\n"), &d).is_err());
        assert!(super::check_hashes(
            &format!("{hash}  pkg/recipe.toml\n{hash}  ghost/recipe.toml\n"),
            &d
        )
        .is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }

    // A real minisign (prehashed) signature of "lang-index-test\n" made with a throwaway key.
    const PUB: &str = "untrusted comment: minisign public key: C3778AE54804CD45\nRWRFzQRI5Yp3wziFwNIzMqDPScaG2jh/ov6X15a0LHE4htrYk73GHCoq\n";
    const SIG: &str = "untrusted comment: signature from rsign secret key\nRURFzQRI5Yp3w6aeNGeYL/4TjO+uRDNpshb0Ja1cMksdmdxkjz7+JNDme3llNU2KSRGs5C1DIqmi5R9YrklYHpEYGf6AXiVH1Qc=\ntrusted comment: timestamp:1791210497\tfile:msg\tprehashed\nmm0TWL8Eo6rZoZD15eGEDZx7sA+ewMB5DKgcT6MEwduKI9wmUhK3AW6M9yb6n+L865PpDKWXHDXNVEEBY32SAQ==\n";

    fn fixture(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let base = std::env::temp_dir().join(format!("lang-sig-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (root, repo) = (base.join("root"), base.join("repo"));
        std::fs::create_dir_all(root.join("etc/lang")).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.join("INDEX"), "lang-index-test\n").unwrap();
        std::fs::write(repo.join("INDEX.minisig"), SIG).unwrap();
        (root, repo)
    }

    #[test]
    fn signed_index_verifies_and_tampering_is_rejected() {
        let (root, repo) = fixture("ok");
        // Unsigned repositories require an explicit development policy.
        assert!(!super::verify_with_policy(&root, &repo, true).unwrap());
        assert!(super::verify_with_policy(&root, &repo, false).is_err());
        std::fs::write(root.join("etc/lang/repo.pub"), PUB).unwrap();
        let pk = minisign_verify::PublicKey::from_file(root.join("etc/lang/repo.pub")).unwrap();
        let sig = minisign_verify::Signature::from_file(repo.join("INDEX.minisig")).unwrap();
        assert!(pk
            .verify(&std::fs::read(repo.join("INDEX")).unwrap(), &sig, false)
            .is_ok());
        std::fs::write(repo.join("INDEX"), "lang-index-test\nextra\n").unwrap();
        assert!(
            super::verify_with_policy(&root, &repo, false).is_err(),
            "modified INDEX must fail"
        );
        std::fs::remove_file(repo.join("INDEX")).unwrap();
        assert!(
            super::verify_with_policy(&root, &repo, false).is_err(),
            "missing INDEX must fail when a key is trusted"
        );
    }
}
