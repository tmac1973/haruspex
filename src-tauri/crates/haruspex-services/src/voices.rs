//! Where saved voices are kept: `<data_dir>/voices/<id>/reference.wav`. The
//! app's `voices` adds saving, listing and the commands.

use std::path::{Path, PathBuf};

/// `<data_dir>/voices/`.
pub fn voices_dir_in(data_dir: &Path) -> PathBuf {
    data_dir.join("voices")
}

/// One voice's folder, refusing an id that could leave `root`.
pub fn voice_dir(root: &Path, id: &str) -> Result<PathBuf, String> {
    let ok = !id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if !ok {
        return Err(format!("No saved voice {id}."));
    }
    Ok(root.join(id))
}

/// The reference clip of voice `id`.
pub fn reference_path(root: &Path, id: &str) -> Result<PathBuf, String> {
    Ok(voice_dir(root, id)?.join("reference.wav"))
}
