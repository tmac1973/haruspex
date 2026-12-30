//! Streaming file hashes, the lower-case hex every digest here is shown as,
//! and the check that a name is one.

use sha2::{Digest, Sha256};
use std::path::Path;
use tokio::io::AsyncReadExt;

/// Hex sha256 of a file, read 1 MiB at a time — model files run to ~38 GB,
/// far too large to read whole. `on_progress(hashed)` is called after every
/// read so long verifications can show movement.
pub async fn sha256_file(path: &Path, mut on_progress: impl FnMut(u64)) -> std::io::Result<String> {
    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    let mut hashed = 0u64;
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        hashed += n as u64;
        on_progress(hashed);
    }
    Ok(hex(&hasher.finalize()))
}

/// Lower-case hex sha256 of an in-memory byte slice.
pub fn sha256_bytes(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// `AB:CD:…`, upper case, as Chrome and Firefox show a certificate's SHA-256.
pub fn fingerprint(der: &[u8]) -> String {
    Sha256::digest(der)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// Lower-case hex, two digits a byte. sha2 0.11's digest output no longer
/// implements `LowerHex`, so `{:x}` on it doesn't compile.
pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

/// `bytes` bytes from the system's random source, as lower-case hex: the
/// ids, tokens and keys the app hands out.
pub fn random_hex(bytes: usize) -> Result<String, String> {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut buf = vec![0u8; bytes];
    SystemRandom::new()
        .fill(&mut buf)
        .map_err(|_| "the system random number generator failed".to_string())?;
    Ok(hex(&buf))
}

/// Exactly 64 lowercase hex characters: a sha256 as [`hex`] writes it.
///
/// This is the path-traversal guard for every cache named by hash (images,
/// audio, notebook files). Because a hash is checked for shape before it is
/// ever joined to a cache directory, `..`, absolute paths and separators
/// cannot be expressed. The protocol handlers rely on this, so keep it
/// strict.
pub fn is_valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The hash a request path ends in: its last segment, when that is exactly
/// a hash ([`is_valid_hash`]). The caller may treat the result as a safe
/// file name with no further sanitising.
pub fn hash_from_path(path: &str) -> Option<String> {
    let candidate = path.rsplit('/').next()?;
    is_valid_hash(candidate).then(|| candidate.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn random_hex_is_two_digits_a_byte_and_differs_each_time() {
        let a = super::random_hex(16).unwrap();
        assert_eq!(a.len(), 32);
        assert!(a
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_ne!(a, super::random_hex(16).unwrap());
    }

    use super::*;

    #[test]
    fn a_hash_is_64_lowercase_hex_and_nothing_else() {
        assert!(is_valid_hash(&"0123456789abcdef".repeat(4)));
        assert!(is_valid_hash(&sha256_bytes(b"abc")));
        for bad in [
            String::new(),
            "../../etc/passwd".into(),
            "A".repeat(64),
            "g".repeat(64),
            "a".repeat(63),
            "a".repeat(65),
            format!("{}/", "a".repeat(63)),
        ] {
            assert!(!is_valid_hash(&bad), "{bad:?}");
        }
    }

    #[test]
    fn a_path_gives_its_last_segment_only_when_that_is_a_hash() {
        for path in [
            "/../../etc/passwd",
            "/",
            "",
            "/short",
            &format!("/{}", "A".repeat(64)),
            &format!("/{}/..", "c".repeat(64)),
        ] {
            assert_eq!(hash_from_path(path), None, "{path:?}");
        }
        let hash = "c".repeat(64);
        assert_eq!(hash_from_path(&format!("/{hash}")), Some(hash.clone()));
        assert_eq!(hash_from_path(&format!("/a/b/{hash}")), Some(hash.clone()));
        assert_eq!(hash_from_path(&hash), Some(hash));
    }

    #[tokio::test]
    async fn hashes_and_reports_progress() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("abc.bin");
        std::fs::write(&path, b"abc").unwrap();
        let mut seen = Vec::new();
        let hash = sha256_file(&path, |n| seen.push(n)).await.unwrap();
        assert_eq!(
            hash,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(seen, vec![3]);
    }

    #[test]
    fn hex_is_lower_case_and_zero_padded() {
        assert_eq!(hex(&[0x00, 0x0f, 0xab, 0xff]), "000fabff");
        assert_eq!(hex(&[]), "");
    }

    #[tokio::test]
    async fn missing_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.bin");
        assert!(sha256_file(&path, |_| {}).await.is_err());
    }
}
