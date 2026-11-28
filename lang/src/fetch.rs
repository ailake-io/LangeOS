use crate::recipe::Source;
use anyhow::{bail, Context, Result};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

const MAX_SOURCE_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const SOURCE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(180);

pub fn download_and_verify(url: &str, expected_sha256: &str, output_path: &str) -> io::Result<()> {
    let response = ureq::get(url)
        .timeout(SOURCE_TIMEOUT)
        .call()
        .map_err(|e| io::Error::other(e.to_string()))?;
    if response
        .header("Content-Length")
        .and_then(|v| v.parse::<u64>().ok())
        .is_some_and(|n| n > MAX_SOURCE_BYTES)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "source exceeds the 8 GiB download limit",
        ));
    }
    let output = Path::new(output_path);
    let temp = output.with_file_name(format!(
        ".{}.{}.part",
        output.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id()
    ));
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    let mut hasher = Sha256::new();
    let mut reader = response.into_reader();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    let result = loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break Ok(format!("{:x}", hasher.clone().finalize())),
            Ok(n) => n,
            Err(e) => break Err(e),
        };
        total += n as u64;
        if total > MAX_SOURCE_BYTES {
            break Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "source exceeds the 8 GiB download limit",
            ));
        }
        hasher.update(&buf[..n]);
        if let Err(e) = file.write_all(&buf[..n]) {
            break Err(e);
        }
    };
    let result = match result {
        Ok(hash) => hash,
        Err(e) => {
            let _ = std::fs::remove_file(&temp);
            return Err(e);
        }
    };

    if result != expected_sha256 {
        let _ = std::fs::remove_file(&temp);
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("SHA-256 mismatch for {url}: expected {expected_sha256}, got {result}"),
        ));
    }

    if let Err(e) = file.sync_all() {
        let _ = std::fs::remove_file(&temp);
        return Err(e);
    }
    drop(file);
    if let Err(e) = std::fs::rename(&temp, output) {
        let _ = std::fs::remove_file(&temp);
        return Err(e);
    }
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
