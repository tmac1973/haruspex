//! The files notebooks keep: attachments and pictures, under
//! `<app_data>/notebook_files/<sha256>`. Unlike the image and audio caches
//! nothing here is evicted while a card, live or in Trash, or a revision
//! of one refers to it; `sweep` removes the rest at startup.

pub mod backup;
pub mod commands;
pub mod protocol;
pub mod transfer;
pub mod work;

use crate::blob_cache;
use crate::db::Database;
use crate::ipc_util::header;
use std::path::{Path, PathBuf};
use tauri::AppHandle;

// The store itself is core's (`haruspex_core::notebook_files`), so a turn
// with no window keeps files in the same folder.
pub use haruspex_core::notebook_files::{
    is_runnable, mime_for_name, path_of, safe_name, store_bytes, store_named_path, StoredFile,
    MAX_FILE_BYTES, MAX_SHARED_BYTES,
};

pub fn dir(app: &AppHandle) -> Result<PathBuf, String> {
    use tauri::Manager;
    let data = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data dir: {e}"))?;
    haruspex_core::notebook_files::dir(&data)
}

/// Remove files nothing refers to any more. Run after the Trash purge.
pub fn sweep(db: &Database, dir: &std::path::Path) -> Result<(), String> {
    blob_cache::remove_strays(dir, &db.notebook_referenced_hashes()?, "notebook file");
    Ok(())
}

/// Keep a file sent as the raw body, named by the `x-name` header, typed by
/// `x-mime` (or by its name when absent).
#[tauri::command]
pub async fn notebook_file_store(
    app: AppHandle,
    request: tauri::ipc::Request<'_>,
) -> Result<StoredFile, String> {
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err("The file must be sent as raw bytes.".into());
    };
    let name = header(&request, "x-name")?;
    let mime = header(&request, "x-mime")
        .ok()
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| mime_for_name(&name).to_string());
    let dir = dir(&app)?;
    let bytes = bytes.clone();
    let size = bytes.len() as u64;
    let hash = tauri::async_runtime::spawn_blocking(move || store_bytes(&dir, &bytes))
        .await
        .map_err(|e| format!("store task panicked: {e}"))??;
    Ok(StoredFile {
        hash,
        name,
        mime,
        size,
    })
}

/// Keep a copy of the file at `path` (one the user picked or dropped).
#[tauri::command]
pub async fn notebook_file_store_path(app: AppHandle, path: String) -> Result<StoredFile, String> {
    let dir = dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || store_named_path(&dir, &PathBuf::from(&path)))
        .await
        .map_err(|e| format!("store task panicked: {e}"))?
}

/// Keep a copy of a file an agent names: `path` inside `workdir` (Chat and
/// the Code tab, confined to the folder like the fs tools), or an absolute
/// path when there's no working folder (the Shell tab, which reads anywhere).
#[tauri::command]
pub async fn notebook_file_store_agent(
    app: AppHandle,
    workdir: Option<String>,
    path: String,
) -> Result<StoredFile, String> {
    let resolved = match workdir.as_deref().filter(|w| !w.is_empty()) {
        Some(w) => crate::fs_tools::path::resolve_in_workdir(
            &crate::fs_tools::path::workdir_path(w)?,
            &path,
        )?,
        None => {
            let p = PathBuf::from(&path);
            if !p.is_absolute() {
                return Err(format!("{path} is not a full path."));
            }
            p
        }
    };
    notebook_file_store_path(app, resolved.to_string_lossy().to_string()).await
}

/// Where a kept file is on disk, for opening it with another app or export.
#[tauri::command]
pub fn notebook_file_path(app: AppHandle, hash: String) -> Result<String, String> {
    Ok(path_of(&dir(&app)?, &hash)?.to_string_lossy().to_string())
}

/// Open a kept file with the app the system uses for its type. The store
/// names files by hash, so a copy named `name` goes in the app's cache
/// first, for the system to tell the type from.
#[tauri::command]
pub async fn notebook_file_open(app: AppHandle, hash: String, name: String) -> Result<(), String> {
    use tauri::Manager;
    let name = safe_name(&name);
    if is_runnable(&name) {
        return Err("This kind of file can run programs, so it isn't opened from a notebook. Use Save a copy… instead.".into());
    }
    let from = path_of(&dir(&app)?, &hash)?;
    let to_dir = app
        .path()
        .app_cache_dir()
        .map_err(|e| format!("No cache folder: {e}"))?
        .join("notebook-open")
        .join(&hash[..16]);
    tauri::async_runtime::spawn_blocking(move || {
        std::fs::create_dir_all(&to_dir).map_err(|e| format!("Could not open the file: {e}"))?;
        let to = to_dir.join(&name);
        if !to.exists() {
            std::fs::copy(&from, &to).map_err(|e| format!("Could not open the file: {e}"))?;
        }
        crate::links::open_notebook_copy(&to)
    })
    .await
    .map_err(|e| format!("open task panicked: {e}"))?
}

/// Keep a picture from the image cache (one an image tool made) as a
/// notebook file, so the cache evicting it later can't break the card.
#[tauri::command]
pub async fn notebook_file_from_image(
    app: AppHandle,
    db: tauri::State<'_, Database>,
    hash: String,
) -> Result<StoredFile, String> {
    use tauri::Manager;
    let data = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data dir: {e}"))?;
    let db = db.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        haruspex_core::notebook_files::store_from_image(&db, &data, &hash)
    })
    .await
    .map_err(|e| format!("store task panicked: {e}"))?
}

/// Save a copy of a kept file to `path`, chosen in a Save dialog.
#[tauri::command]
pub async fn notebook_file_save_as(
    app: AppHandle,
    hash: String,
    path: String,
) -> Result<(), String> {
    let from = path_of(&dir(&app)?, &hash)?;
    blob_cache::save_as(&from, Path::new(&path), "file")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::temp_dir;

    #[test]
    fn same_bytes_are_kept_once() {
        let dir = temp_dir("nbfiles-dedupe");
        let a = store_bytes(&dir, b"hello").unwrap();
        let b = store_bytes(&dir, b"hello").unwrap();
        assert_eq!(a, b);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    }

    #[test]
    fn store_path_hashes_like_store_bytes() {
        let dir = temp_dir("nbfiles-path");
        let src_dir = temp_dir("nbfiles-src");
        let src = src_dir.join("notes.txt");
        std::fs::write(&src, b"some notes").unwrap();
        let (hash, size) = haruspex_core::notebook_files::store_path(&dir, &src).unwrap();
        assert_eq!(hash, blob_cache::hash_bytes(b"some notes"));
        assert_eq!(size, 10);
        assert!(path_of(&dir, &hash).is_ok());
        // No .part left behind.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    }

    #[test]
    fn bad_hashes_and_empty_files_are_refused() {
        let dir = temp_dir("nbfiles-bad");
        assert!(path_of(&dir, "../../etc/passwd").is_err());
        assert!(store_bytes(&dir, b"").is_err());
    }

    #[test]
    fn sweep_keeps_what_revisions_still_use() {
        let dir = temp_dir("nbfiles-sweep");
        let db = Database::open_in_memory();
        let kept = store_bytes(&dir, b"old version").unwrap();
        let stray = store_bytes(&dir, b"nobody").unwrap();
        let nb = db.notebook_create("N", &[]).unwrap();
        let card = db
            .notebook_card_add(
                &nb.id,
                None,
                &crate::db::NewCard {
                    kind: "attachment".into(),
                    title: String::new(),
                    body: String::new(),
                    meta: format!(
                        r#"{{"hash":"{kept}","name":"a.txt","mime":"text/plain","size":11}}"#
                    ),
                    rows: None,
                },
                r#"{"kind":"user"}"#,
            )
            .unwrap();
        // Replace the file: the old hash now lives only in a revision.
        let newer = store_bytes(&dir, b"new version").unwrap();
        db.notebook_card_update(
            &card.id,
            card.version,
            None,
            None,
            Some(&format!(
                r#"{{"hash":"{newer}","name":"a.txt","mime":"text/plain","size":11}}"#
            )),
            r#"{"kind":"user"}"#,
        )
        .unwrap();
        sweep(&db, &dir).unwrap();
        assert!(path_of(&dir, &kept).is_ok());
        assert!(path_of(&dir, &newer).is_ok());
        assert!(path_of(&dir, &stray).is_err());
    }

    #[test]
    fn runnable_names_and_safe_names() {
        assert!(is_runnable("setup.EXE"));
        assert!(is_runnable("run.sh"));
        assert!(!is_runnable("report.pdf"));
        assert_eq!(safe_name("../../.bashrc"), "bashrc");
        assert_eq!(safe_name("a/b:c?.pdf"), "b_c_.pdf");
        assert_eq!(safe_name(""), "file");
    }

    #[test]
    fn mime_by_extension() {
        assert_eq!(mime_for_name("a.PDF"), "application/pdf");
        assert_eq!(mime_for_name("photo.jpeg"), "image/jpeg");
        assert_eq!(mime_for_name("noext"), "application/octet-stream");
    }
}
