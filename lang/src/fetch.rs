use crate::recipe::Source;
use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

pub fn download_and_verify(
    url: &str,
    expected_sha256: &str,
    output_path: &str,
) -> io::Result<()> {
    let response = ureq::get(url)
        .call()
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
    let mut bytes = Vec::new();
    response.into_reader().read_to_end(&mut bytes)?;

    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let result = format!("{:x}", hasher.finalize());

    if result != expected_sha256 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Falha na verificação do Hash SHA-256!",
        ));
    }

    let mut file = File::create(output_path)?;
    file.write_all(&bytes)?;
    Ok(())
}

pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Fetch a source tarball into the cache (<root>/var/cache/lang/sources),
/// returning the cached path. Skips the download when a cached file with a
/// matching hash already exists. Supports http(s)://, file:// and paths
/// relative to the recipe directory.
pub fn fetch_source(source: &Source, recipe_dir: &Path, cache_dir: &Path) -> Result<PathBuf> {
    let filename = source
        .url
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .context("source URL has no filename")?;
    let cached = cache_dir.join(format!("{}-{}", source.sha256, filename));

    if cached.exists() && sha256_file(&cached)? == source.sha256 {
        println!("  source cached: {}", cached.display());
        return Ok(cached);
    }

    std::fs::create_dir_all(cache_dir)?;
    let url = &source.url;
    if url.starts_with("http://") || url.starts_with("https://") {
        println!("  downloading {}", url);
        download_and_verify(url, &source.sha256, cached.to_str().unwrap())
            .map_err(|e| anyhow::anyhow!(e))?;
    } else {
        let local = match url.strip_prefix("file://") {
            Some(p) => PathBuf::from(p),
            None => recipe_dir.join(url),
        };
        let actual = sha256_file(&local)
            .with_context(|| format!("reading local source {}", local.display()))?;
        if actual != source.sha256 {
            bail!(
                "SHA-256 mismatch for {}: expected {}, got {}",
                local.display(),
                source.sha256,
                actual
            );
        }
        std::fs::copy(&local, &cached)?;
    }
    Ok(cached)
}

#[cfg(test)]
mod tests {
    #[test]
    fn sha256_of_a_known_file() {
        let f = std::env::temp_dir().join(format!("lang-sha-{}", std::process::id()));
        std::fs::write(&f, "abc").unwrap();
        assert_eq!(
            super::sha256_file(&f).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        std::fs::remove_file(&f).unwrap();
    }
}
