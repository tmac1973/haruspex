//! The files notebooks keep: attachments and pictures, under
//! `<data_dir>/notebook_files/<sha256>`. Unlike the image and audio caches
//! nothing here is evicted while a card, live or in Trash, or a revision of
//! one refers to it; the desktop sweeps the rest at startup.
//!
//! In core so a turn with no window can add an attachment or image card
//! (`notebook_add_card`), and shared with the desktop's commands, which keep
//! files in the same folder.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::Serialize;
use sha2::{Digest, Sha256};

/// The largest notebook file another computer or the web client may read.
pub const MAX_SHARED_BYTES: usize = 25 * 1_048_576;

/// The largest file a notebook keeps.
pub const MAX_FILE_BYTES: u64 = 200 * 1_048_576;

/// A stored file, as a card's `meta` records it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export, rename = "NotebookFile")]
pub struct StoredFile {
    pub hash: String,
    pub name: String,
    pub mime: String,
    #[ts(type = "number")]
    pub size: u64,
}

/// `<data_dir>/notebook_files`, made when missing.
pub fn dir(data_dir: &Path) -> Result<PathBuf, String> {
    let dir = data_dir.join("notebook_files");
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Failed to create notebook file cache dir: {e}"))?;
    Ok(dir)
}

/// Exactly 64 lowercase hex characters: the guard against a path in a hash.
pub fn is_valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The MIME type for a file name, by extension; generic bytes otherwise.
pub fn mime_for_name(name: &str) -> &'static str {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "avif" => "image/avif",
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" | "markdown" => "text/markdown",
        "csv" => "text/csv",
        "json" => "application/json",
        "html" | "htm" => "text/html",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "odt" => "application/vnd.oasis.opendocument.text",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "zip" => "application/zip",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        _ => "application/octet-stream",
    }
}

fn too_big(size: u64) -> Result<(), String> {
    if size > MAX_FILE_BYTES {
        Err("Files over 200 MB can't be added.".into())
    } else {
        Ok(())
    }
}

/// Keep `bytes` and return its hash. Same bytes, same file.
pub fn store_bytes(dir: &Path, bytes: &[u8]) -> Result<String, String> {
    if bytes.is_empty() {
        return Err("The file is empty.".into());
    }
    too_big(bytes.len() as u64)?;
    let hash = crate::hash_util::sha256_bytes(bytes);
    let final_path = dir.join(&hash);
    if !final_path.exists() {
        let part = dir.join(format!("{hash}.part"));
        std::fs::write(&part, bytes).map_err(|e| format!("Could not keep the file: {e}"))?;
        std::fs::rename(&part, &final_path).map_err(|e| {
            let _ = std::fs::remove_file(&part);
            format!("Could not keep the file: {e}")
        })?;
    }
    Ok(hash)
}

/// Copy the file at `path` in, hashing as it goes. Returns its hash and size.
pub fn store_path(dir: &Path, path: &Path) -> Result<(String, u64), String> {
    let meta =
        std::fs::metadata(path).map_err(|e| format!("Can't read {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a file.", path.display()));
    }
    too_big(meta.len())?;
    if meta.len() == 0 {
        return Err("The file is empty.".into());
    }
    let mut src =
        std::fs::File::open(path).map_err(|e| format!("Can't open {}: {e}", path.display()))?;
    let part = dir.join(format!(
        "incoming-{}.part",
        crate::hash_util::random_hex(8)?
    ));
    let result = (|| {
        let mut out =
            std::fs::File::create(&part).map_err(|e| format!("Could not keep the file: {e}"))?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 1 << 16];
        let mut size = 0u64;
        loop {
            let n = src
                .read(&mut buf)
                .map_err(|e| format!("Can't read {}: {e}", path.display()))?;
            if n == 0 {
                break;
            }
            size += n as u64;
            too_big(size)?;
            hasher.update(&buf[..n]);
            out.write_all(&buf[..n])
                .map_err(|e| format!("Could not keep the file: {e}"))?;
        }
        let hash = crate::hash_util::hex(&hasher.finalize());
        let final_path = dir.join(&hash);
        if final_path.exists() {
            let _ = std::fs::remove_file(&part);
        } else {
            std::fs::rename(&part, &final_path)
                .map_err(|e| format!("Could not keep the file: {e}"))?;
        }
        Ok((hash, size))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

/// Keep a copy of the file at `path`, named by its file name.
pub fn store_named_path(dir: &Path, path: &Path) -> Result<StoredFile, String> {
    let (hash, size) = store_path(dir, path)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".into());
    Ok(StoredFile {
        mime: mime_for_name(&name).to_string(),
        hash,
        name,
        size,
    })
}

/// Keep a picture from the image cache (`<data_dir>/images`, one an image
/// tool made) as a notebook file, so the cache evicting it later can't break
/// the card.
pub fn store_from_image(
    db: &crate::db::UserDb,
    data_dir: &Path,
    hash: &str,
) -> Result<StoredFile, String> {
    let gone = || "That picture is no longer kept.".to_string();
    if !is_valid_hash(hash) {
        return Err(gone());
    }
    let row = db.image_by_hash(hash)?.ok_or_else(gone)?;
    let src = data_dir.join("images").join(hash);
    if !src.is_file() {
        return Err(gone());
    }
    let (stored, size) = store_path(&dir(data_dir)?, &src)?;
    let ext = row
        .mime
        .rsplit('/')
        .next()
        .unwrap_or("png")
        .replace("jpeg", "jpg");
    Ok(StoredFile {
        hash: stored,
        name: format!("picture.{ext}"),
        mime: row.mime,
        size,
    })
}

/// `<dir>/<hash>` when the hash is well formed and the file is there.
pub fn path_of(dir: &Path, hash: &str) -> Result<PathBuf, String> {
    if !is_valid_hash(hash) {
        return Err("Not a notebook file.".into());
    }
    let p = dir.join(hash);
    if p.is_file() {
        Ok(p)
    } else {
        Err("That file is no longer kept.".into())
    }
}

/// Extensions the system would run rather than show: opening one of these
/// is refused, and Save a copy… is the way to get it out.
const RUNNABLE: &[&str] = &[
    "exe", "msi", "bat", "cmd", "com", "scr", "ps1", "vbs", "js", "jse", "wsf", "hta", "lnk", "sh",
    "bash", "zsh", "csh", "command", "desktop", "app", "appimage", "run", "bin", "jar", "py",
    "pyw", "pl", "rb", "deb", "rpm", "pkg", "dmg", "reg", "url", "scpt",
];

/// Whether a file named `name` would run code if opened.
pub fn is_runnable(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| RUNNABLE.contains(&e.to_ascii_lowercase().as_str()))
}

/// A file name safe to create: no folders, no leading dots, nothing empty.
pub fn safe_name(name: &str) -> String {
    let base = Path::new(name)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"/\\|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim_start_matches('.').trim();
    if trimmed.is_empty() {
        "file".into()
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::InstanceDb;

    #[test]
    fn a_file_is_kept_once_by_its_content() {
        let tmp = tempfile::tempdir().unwrap();
        let store = dir(tmp.path()).unwrap();
        let a = tmp.path().join("notes.md");
        std::fs::write(&a, "# hello").unwrap();
        let kept = store_named_path(&store, &a).unwrap();
        assert_eq!(kept.name, "notes.md");
        assert_eq!(kept.mime, "text/markdown");
        assert_eq!(kept.size, 7);
        assert_eq!(kept.hash, crate::hash_util::sha256_bytes(b"# hello"));
        assert_eq!(store_bytes(&store, b"# hello").unwrap(), kept.hash);
        assert!(path_of(&store, &kept.hash).is_ok());
        assert!(path_of(&store, "../etc/passwd").is_err());
    }

    #[test]
    fn an_empty_file_or_a_folder_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let store = dir(tmp.path()).unwrap();
        let empty = tmp.path().join("empty.txt");
        std::fs::write(&empty, "").unwrap();
        assert!(store_named_path(&store, &empty).is_err());
        assert!(store_named_path(&store, tmp.path()).is_err());
    }

    #[test]
    fn a_picture_the_image_tools_made_is_kept_as_a_notebook_file() {
        let tmp = tempfile::tempdir().unwrap();
        let db = InstanceDb::open_in_memory();
        let png = b"\x89PNG not really";
        let hash = crate::hash_util::sha256_bytes(png);
        std::fs::create_dir_all(tmp.path().join("images")).unwrap();
        std::fs::write(tmp.path().join("images").join(&hash), png).unwrap();
        assert!(store_from_image(&db.user(), tmp.path(), &hash).is_err());
        db.user()
            .insert_image(&crate::db::ImageRow {
                hash: hash.clone(),
                source_url: String::new(),
                source: "generated".into(),
                mime: "image/png".into(),
                width: 4,
                height: 4,
                bytes: png.len() as i64,
                license: None,
                attribution: None,
                description_url: None,
                embeddable: false,
                created_at: 0,
                last_used_at: 0,
            })
            .unwrap();
        let kept = store_from_image(&db.user(), tmp.path(), &hash).unwrap();
        assert_eq!(kept.name, "picture.png");
        assert_eq!(kept.mime, "image/png");
        assert!(tmp.path().join("notebook_files").join(&kept.hash).is_file());
        assert!(store_from_image(&db.user(), tmp.path(), "nope").is_err());
    }
}
