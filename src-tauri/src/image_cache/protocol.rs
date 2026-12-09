//! The `haruspex-img://` URI scheme: serves one cached image by hash.
//!
//! Why a custom scheme rather than data: URLs over IPC — the alternative the
//! codebase already uses for `fs_read_image` thumbnails. A thumbnail is one
//! transient tool step; chat images persist for the life of a conversation,
//! and Svelte renders every message in it. Base64 for a 50-message chat would
//! sit in webview memory all at once. Streaming from disk keeps that flat.
//!
//! **URL shape.** The hash goes in the *path*, never the host:
//!
//! ```text
//!   haruspex-img://localhost/<hash>          Linux, macOS
//!   http://haruspex-img.localhost/<hash>     Windows
//! ```
//!
//! A DNS label caps at 63 characters and our hash is 64, so a hash-as-host URL
//! is malformed and would be rejected or mangled before it ever reached this
//! handler. Tauri's own `asset://localhost/` scheme uses the same
//! host-plus-path shape for the same reason. Parsing the last path segment
//! works unchanged across both platform forms.

use super::cache_dir;
use crate::db::Database;
use crate::protocol_util::empty;
pub use haruspex_services::image_cache::{hash_from_path, hash_from_url};
use log::warn;
use tauri::http::{Request, Response, StatusCode};
use tauri::{AppHandle, Manager};

/// Serve one image. Every failure is a status code — a broken `<img>` at
/// worst, never a panic in the webview's resource loader.
pub fn handle(app: &AppHandle, request: Request<Vec<u8>>) -> Response<Vec<u8>> {
    let Some(hash) = hash_from_path(request.uri().path()) else {
        return empty(StatusCode::BAD_REQUEST);
    };
    let (mime, bytes) = match load(app, &hash) {
        Ok(found) => found,
        Err(status) => return empty(status),
    };
    crate::protocol_util::immutable(mime, bytes)
}

/// One cached image's type and bytes, by an already validated hash. Also
/// what Settings → Remote control's page is served from (`owner/`).
pub fn load(app: &AppHandle, hash: &str) -> Result<(String, Vec<u8>), StatusCode> {
    let dir = cache_dir(app).map_err(|e| {
        warn!("image cache dir unavailable: {}", e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    super::load_in(&app.state::<Database>(), &dir, hash)
}

/// Lets every webview display `haruspex-img:` URLs from a page served over
/// `http:`, which is what the dev build is (Vite on `http://localhost:1420`).
///
/// WebKitGTK 2.54 refuses that with "Unsafe attempt to load URL … Domains,
/// protocols and ports must match": a custom scheme no longer passes its
/// cross-origin display check from an `http:` page, though it still does from
/// a custom-scheme page such as the packaged build's `tauri://localhost`.
/// Putting the scheme on the view's allowlist is the narrowest switch that
/// clears it; disabling web security is the only other one that does.
/// Harmless in packaged builds, where the check already passes.
pub fn webview_plugin<R: tauri::Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri::plugin::Builder::new("haruspex-img")
        .on_webview_ready(|webview| {
            #[cfg(target_os = "linux")]
            if let Err(e) = webview.with_webview(|platform| {
                use webkit2gtk::WebViewExt;
                // haruspex-audio (audio_cache::protocol) needs the same pass.
                platform.inner().set_cors_allowlist(&[
                    "haruspex-img://*/*",
                    "haruspex-audio://*/*",
                    "haruspex-notebook-file://*/*",
                ]);
            }) {
                warn!(
                    "could not allowlist haruspex-img for {}: {}",
                    webview.label(),
                    e
                );
            }
            #[cfg(not(target_os = "linux"))]
            let _ = webview;
        })
        .build()
}
