//! Files on their way between a browser and this computer: an upload a host
//! command reads next (a voice's clip, a backup to restore), or a file a host
//! command made for the browser to download (a notebook backup). Each has an
//! id the browser holds instead of a path, and a day after it was written it
//! is swept away.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use tauri::{AppHandle, Manager};

/// How long a staged file is kept.
const KEEP: Duration = Duration::from_secs(24 * 60 * 60);

pub fn dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_cache_dir()
        .map_err(|e| format!("No cache folder: {e}"))?
        .join("browser-transfers");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Can't make {}: {e}", dir.display()))?;
    Ok(dir)
}

/// A new id for a file named `name`: random, keeping a short extension so
/// what reads it can tell the type.
fn new_id(name: &str) -> String {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty() && e.len() <= 8 && e.chars().all(|c| c.is_ascii_alphanumeric()))
        .map(|e| format!(".{}", e.to_ascii_lowercase()))
        .unwrap_or_default();
    format!("{}{ext}", uuid::Uuid::new_v4())
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('.')
        && !id.contains("..")
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
}

/// Remove staged files older than [`KEEP`].
fn sweep(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age > KEEP);
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// A place for a new file named `name`: its id and its path.
pub fn reserve_in(dir: &Path, name: &str) -> (String, PathBuf) {
    sweep(dir);
    let id = new_id(name);
    let path = dir.join(&id);
    (id, path)
}

/// Keep `bytes` and return their id.
pub fn put_in(dir: &Path, name: &str, bytes: &[u8]) -> Result<String, String> {
    let (id, path) = reserve_in(dir, name);
    std::fs::write(&path, bytes).map_err(|e| format!("Can't keep the upload: {e}"))?;
    Ok(id)
}

/// The staged file `id`, if it is still here.
pub fn path_in(dir: &Path, id: &str) -> Result<PathBuf, String> {
    let path = dir.join(id);
    if valid_id(id) && path.is_file() {
        Ok(path)
    } else {
        Err("That upload is gone; pick the file again.".to_string())
    }
}

/// The MIME type a staged file is served as.
pub fn mime_for(id: &str) -> &'static str {
    match Path::new(id).extension().and_then(|e| e.to_str()) {
        Some("zip") => "application/zip",
        Some("md") => "text/markdown; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_upload_comes_back_by_its_id() {
        let dir = tempfile::tempdir().unwrap();
        let id = put_in(dir.path(), "Backup Nov.ZIP", b"PK").unwrap();
        assert!(id.ends_with(".zip"));
        assert_eq!(
            std::fs::read(path_in(dir.path(), &id).unwrap()).unwrap(),
            b"PK"
        );
        assert_eq!(mime_for(&id), "application/zip");
    }

    #[test]
    fn an_id_never_leaves_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("x"), b"").unwrap();
        for id in ["../x", "a/b", ".hidden", "", "x/../x"] {
            assert!(path_in(dir.path(), id).is_err(), "{id}");
        }
        assert!(path_in(dir.path(), "x").is_ok());
    }

    #[test]
    fn a_strange_extension_is_dropped() {
        assert!(!new_id("clip.w@v").contains('.'));
        assert!(!new_id("noext").contains('.'));
        assert!(new_id("talk.webm").ends_with(".webm"));
    }
}
