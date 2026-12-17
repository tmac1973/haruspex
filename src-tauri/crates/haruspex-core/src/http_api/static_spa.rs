//! Static SPA asset server for the unified SvelteKit build, with strict
//! path-traversal protection and `index.html` client-route fallback. The
//! files come from a [`SpaAssets`]: a folder on disk ([`SpaDir`], for
//! `haruspex-server` and dev builds) or the assets a desktop build carries
//! inside its binary.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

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

/// Where the web client's files come from.
pub trait SpaAssets: Send + Sync + 'static {
    /// The file at `rel`, a path already checked to stay inside the build,
    /// or `None` when there is no such file. Never a fallback page.
    fn read(&self, rel: &Path) -> Option<Vec<u8>>;
}

/// The web client's files in a folder on disk.
pub struct SpaDir(pub PathBuf);

impl SpaAssets for SpaDir {
    fn read(&self, rel: &Path) -> Option<Vec<u8>> {
        let path = self.0.join(rel);
        if path.is_file() {
            std::fs::read(path).ok()
        } else {
            None
        }
    }
}

/// Serve a static asset from `assets` or fall back to `index.html` for SPA routes.
pub async fn serve_spa_request(assets: Arc<dyn SpaAssets>, uri: Uri) -> impl IntoResponse {
    let req_path = uri.path();
    if req_path.starts_with("/api/") {
        return (StatusCode::NOT_FOUND, "Not found").into_response();
    }
    let Some(rel) = safe_rel_path(req_path) else {
        return (StatusCode::BAD_REQUEST, "Invalid path").into_response();
    };

    let index = PathBuf::from("index.html");
    let rel = if rel.as_os_str().is_empty() {
        index.clone()
    } else {
        rel
    };
    let found = tokio::task::spawn_blocking(move || {
        assets
            .read(&rel)
            .map(|bytes| (rel, bytes))
            .or_else(|| assets.read(&index).map(|bytes| (index, bytes)))
    })
    .await
    .ok()
    .flatten();

    match found {
        Some((target, bytes)) => {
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
        None => (StatusCode::NOT_FOUND, "SPA build not found").into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// Files held in memory, the way a desktop build's embedded assets are.
    struct Files(HashMap<PathBuf, &'static str>);

    impl SpaAssets for Files {
        fn read(&self, rel: &Path) -> Option<Vec<u8>> {
            self.0.get(rel).map(|s| s.as_bytes().to_vec())
        }
    }

    fn files() -> Arc<dyn SpaAssets> {
        Arc::new(Files(HashMap::from([
            (PathBuf::from("index.html"), "<html>page</html>"),
            (PathBuf::from("_app/app.js"), "app()"),
        ])))
    }

    async fn get(assets: Arc<dyn SpaAssets>, path: &str) -> (StatusCode, String, String) {
        let response = serve_spa_request(assets, path.parse().unwrap())
            .await
            .into_response();
        let status = response.status();
        let ct = response.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .to_string();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, ct, String::from_utf8(body.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn a_source_other_than_a_folder_serves_files_and_routes() {
        let (status, ct, body) = get(files(), "/").await;
        assert_eq!(
            (status, body.as_str()),
            (StatusCode::OK, "<html>page</html>")
        );
        assert!(ct.starts_with("text/html"));

        let (_, ct, body) = get(files(), "/_app/app.js").await;
        assert_eq!(body, "app()");
        assert!(ct.starts_with("application/javascript"));

        let (_, ct, body) = get(files(), "/chat/123").await;
        assert_eq!(body, "<html>page</html>");
        assert!(ct.starts_with("text/html"));
    }

    #[tokio::test]
    async fn no_index_is_not_found() {
        let empty: Arc<dyn SpaAssets> = Arc::new(Files(HashMap::new()));
        let response = serve_spa_request(empty, "/".parse().unwrap())
            .await
            .into_response();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
}
