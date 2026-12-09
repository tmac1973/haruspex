//! On-disk cache for audio and video the app generated: songs, and clips
//! from a llama-toolchest video instance, which play the same way.
//!
//! The server that made a song or clip keeps it for a day at most
//! (llama-toolchest prunes jobs after 24 h), so Haruspex keeps its own copy:
//! content-addressed under `<app_data_dir>/audio/`, and served to Settings →
//! Remote control's page over `/api/v1/audio/<hash>` with Range support so a
//! player can seek.
//!
//! The desktop's players read the bytes over IPC (`audio_read_bytes`) and
//! play a `blob:` URL: WebKitGTK 2.54 won't play `<audio>` from a custom
//! scheme (MEDIA_ERR_SRC_NOT_SUPPORTED, measured 2026-10-25; see
//! `src/lib/audio/playable.ts`). The `haruspex-audio://` scheme still names a
//! song in a message, and still serves it, but no player loads from it.
//!
//! It mirrors `image_cache` in shape (hash-named files, rows in `db/audio.rs`,
//! a startup sweep) but not in policy. Linked audio is the user's work and is
//! never evicted; only unlinked audio is, and unlinked audio survives an hour
//! after it was made so a chat not saved yet, or Settings → Music generation's test clip,
//! does not lose it on the next start.

pub mod commands;
pub mod protocol;

pub use haruspex_services::audio_cache::*;

use std::path::PathBuf;
use tauri::{AppHandle, Manager};

/// `<app_data_dir>/audio/`, created if absent.
pub fn cache_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let data = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data dir: {}", e))?;
    cache_dir_in(&data)
}
