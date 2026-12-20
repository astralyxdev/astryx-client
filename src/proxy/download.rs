//! Downloading the cores Astryx runs (Xray, mihomo): fetched over HTTPS,
//! checked against the SHA-256 their release publishes, unpacked in-process
//! (zip or gzip) and put in place as an executable.

use std::io::Read;
use std::path::Path;
use std::time::Duration;

use sha2::{Digest, Sha256};

// Bound the decoded executable independently of the compressed download.
const MAX_CORE_BYTES: u64 = 256 * 1024 * 1024;

pub fn fetch(url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(180)))
        .build()
        .into();
    agent
        .get(url)
        .header("User-Agent", "Astryx")
        .call()
        .map_err(|e| format!("couldn't download {url}: {e}"))?
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(|e| e.to_string())
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// `bytes` must hash to `expected` (hex, any case).
pub fn verify(bytes: &[u8], expected: &str) -> Result<(), String> {
    if sha256_hex(bytes) == expected.trim().to_ascii_lowercase() {
        Ok(())
    } else {
        Err("the download doesn't match its SHA-256; not installed".into())
    }
}

fn read_core(reader: impl Read, limit: u64) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    reader.take(limit + 1).read_to_end(&mut bytes).map_err(|e| format!("couldn't unpack the download: {e}"))?;
    if bytes.len() as u64 > limit {
        return Err("unpacked executable exceeds the size limit".into());
    }
    Ok(bytes)
}

/// Read a regular file by basename, including releases with a nested directory.
pub fn unzip(archive: &[u8], name: &str) -> Result<Vec<u8>, String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(archive)).map_err(|e| format!("not a zip: {e}"))?;
    for i in 0..zip.len() {
        let file = zip.by_index(i).map_err(|e| e.to_string())?;
        if file.is_file() && file.enclosed_name().is_some_and(|path| path.file_name() == Some(name.as_ref())) {
            return read_core(file, MAX_CORE_BYTES);
        }
    }
    Err(format!("{name} isn't in the download"))
}

pub fn gunzip(archive: &[u8]) -> Result<Vec<u8>, String> {
    read_core(flate2::read::GzDecoder::new(archive), MAX_CORE_BYTES)
}

/// Writes an executable to `dest` (via a temporary file, so a running copy
/// is never half-written).
pub fn install_executable(bytes: &[u8], dest: &Path) -> Result<(), String> {
    let dir = dest.parent().ok_or("no folder to install into")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let fresh = dest.with_extension("new");
    std::fs::write(&fresh, bytes).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fresh, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    // Windows can't replace a running executable; it's stopped first.
    #[cfg(windows)]
    {
        let _ = std::fs::remove_file(dest);
    }
    std::fs::rename(&fresh, dest).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};

    #[test]
    fn zip_selects_only_an_enclosed_regular_file() {
        let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        archive.add_directory("xray/", options).unwrap();
        archive.add_symlink("link/xray", "other", options).unwrap();
        archive.start_file("../xray", options).unwrap();
        archive.write_all(b"outside").unwrap();
        archive.start_file("release/bin/xray", options).unwrap();
        archive.write_all(b"executable").unwrap();
        let bytes = archive.finish().unwrap().into_inner();
        assert_eq!(unzip(&bytes, "xray").unwrap(), b"executable");
        assert!(unzip(&bytes, "missing").is_err());
    }

    #[test]
    fn unpacking_enforces_the_decoded_size_limit() {
        assert_eq!(read_core(&b"core"[..], 4).unwrap(), b"core");
        assert!(read_core(&b"core!"[..], 4).is_err());
    }

    #[test]
    fn sha256_of_abc() {
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert!(verify(b"abc", "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD").is_ok());
    }
}
