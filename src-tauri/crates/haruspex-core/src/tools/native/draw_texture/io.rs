//! Where a `draw_texture` or `make_asset` call reads and writes.

use std::path::{Path, PathBuf};

use crate::tools::native::fs::{resolve_path, shown};
use crate::tools::registry::ToolExecContext;

/// The largest picture a call reads (a sprite, a palette's source).
const MAX_READ_BYTES: u64 = 32 * 1024 * 1024;

/// A relative path joined to the working folder as text, an absolute one as
/// it is (`resolveShellPath` in the window). A WSL session's folder is its
/// distro's share here; its seeds and messages use the Linux path.
pub fn named_path(path: &str, workdir: Option<&Path>) -> String {
    if let Some((_, linux)) = crate::wsl_path::parse_wsl_unc(path) {
        return linux;
    }
    let Some(dir) = workdir else {
        return path.to_string();
    };
    let bytes = path.as_bytes();
    let drive = bytes.len() > 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\');
    if path.is_empty() || path.starts_with('/') || path.starts_with("\\\\") || drive {
        return path.to_string();
    }
    let dir = dir.to_string_lossy();
    let dir = match crate::wsl_path::parse_wsl_unc(&dir) {
        Some((_, linux)) => linux,
        None => dir.into_owned(),
    };
    let base = dir.trim_end_matches(['/', '\\']);
    let rel = path.strip_prefix("./").unwrap_or(path);
    format!("{base}/{rel}")
}

fn bare(e: String) -> String {
    e.strip_prefix("Error: ").map(String::from).unwrap_or(e)
}

/// The file `path` would be written to, checked before anything is drawn.
pub fn writable(path: &str, workdir: Option<&Path>, overwrite: bool) -> Result<PathBuf, String> {
    let resolved =
        resolve_path(path, workdir).map_err(|e| format!("Could not write {path}: {}", bare(e)))?;
    if !overwrite && resolved.exists() {
        return Err(format!(
            "{path} already exists. Choose another name, or pass overwrite: true."
        ));
    }
    Ok(resolved)
}

/// Write a file the call made, its folder too, and note it as made.
pub async fn write(ctx: &ToolExecContext, file: &Path, bytes: &[u8]) -> Result<(), String> {
    let made = match file.parent() {
        Some(parent) => tokio::fs::create_dir_all(parent).await,
        None => Ok(()),
    };
    let scope = crate::tools::created_files::scope_for(ctx.profile, &ctx.session_id);
    let saved = crate::tools::created_files::track_write(
        ctx.db.as_deref(),
        scope.as_deref(),
        file,
        tokio::fs::write(file, bytes),
    );
    made.and(saved.await).map_err(|e| {
        format!(
            "Could not write {}: {e}",
            shown(file, ctx.workdir.as_deref())
        )
    })
}

/// The file `path` names, to be read.
pub fn readable(path: &str, workdir: Option<&Path>) -> Result<PathBuf, String> {
    resolve_path(path, workdir).map_err(bare)
}

/// The bytes of a picture the call names.
pub async fn read(path: &str, workdir: Option<&Path>) -> Result<Vec<u8>, String> {
    let file = readable(path, workdir)?;
    let len = tokio::fs::metadata(&file)
        .await
        .map_err(|e| e.to_string())?
        .len();
    if len > MAX_READ_BYTES {
        return Err("it is over 32 MB".into());
    }
    tokio::fs::read(&file).await.map_err(|e| e.to_string())
}
