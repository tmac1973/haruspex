//! Static SPA asset server for the unified SvelteKit `build/` directory
//! with strict path-traversal protection and `index.html` client-route fallback.

use std::path::{Component, Path, PathBuf};

use axum::http::{header, StatusCode, Uri};
use axum::response::IntoResponse;

fn content_type_for(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("wasm") => "application/wasm",
        _ => "application/octet-stream",
    }
}

fn safe_rel_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim_start_matches('/');
    let mut rel = PathBuf::new();
    for comp in Path::new(trimmed).components() {
        match comp {
            Component::Normal(seg) => rel.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(rel)
}

/// Serve a static asset from `spa_dir` or fall back to `index.html` for SPA routes.
pub async fn serve_spa_request(spa_dir: &Path, uri: Uri) -> impl IntoResponse {
    let req_path = uri.path();
    if req_path.starts_with("/api/") {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    }
    let Some(rel) = safe_rel_path(req_path) else {
        return (StatusCode::BAD_REQUEST, "Invalid path").into_response();
    };

    let candidate = if rel.as_os_str().is_empty() {
        spa_dir.join("index.html")
    } else {
        spa_dir.join(&rel)
    };

    let target = if candidate.is_file() {
        candidate
    } else {
        spa_dir.join("index.html")
    };

    match tokio::fs::read(&target).await {
        Ok(bytes) => {
            let ct = content_type_for(&target);
            let cache = if target.ends_with("index.html") {
                "no-cache"
            } else {
                "public, max-age=31536000, immutable"
            };
            (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, ct.to_string()),
                    (header::CACHE_CONTROL, cache.to_string()),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
                    (header::X_FRAME_OPTIONS, "DENY".to_string()),
                    (
                        header::HeaderName::from_static("content-security-policy"),
                        "frame-ancestors 'none'".to_string(),
                    ),
                ],
                bytes,
            )
                .into_response()
        }
        Err(_) => (StatusCode::NOT_FOUND, "SPA build not found").into_response(),
    }
}
