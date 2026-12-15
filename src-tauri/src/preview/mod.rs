//! The Code tab's web preview window: a session's folder served on loopback
//! HTTP by `haruspex_services::preview`, for its preview window (`/preview`)
//! and for the Playwright MCP server. What stays here is the window's: the
//! commands, the reload watcher (`watch`) and stopping a session's preview
//! when its window closes.

pub mod watch;

pub use haruspex_services::preview::PreviewServer;
use serde::Serialize;

/// What `preview_serve` hands back.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct PreviewServe {
    /// The page's address, for the window and for `browser_navigate`.
    pub url: String,
}

/// The preview server the app manages: its pages may be framed by the
/// app's own windows.
pub fn new_server() -> PreviewServer {
    PreviewServer::new(crate::protocol_util::FRAME_ANCESTORS_CSP)
}

/// The session id a preview window's label names: `preview-<id>`.
pub fn session_for_label(label: &str) -> Option<&str> {
    label.strip_prefix("preview-").filter(|s| !s.is_empty())
}

/// Serve a Code session's folder and return the address of `path` in it,
/// an `.html` or `.htm` file relative to `root`.
#[tauri::command]
pub async fn preview_serve(
    server: tauri::State<'_, PreviewServer>,
    session_id: String,
    root: String,
    path: String,
) -> Result<PreviewServe, String> {
    let url = server.serve(&session_id, &root, &path).await?;
    Ok(PreviewServe { url })
}

/// Stop serving a session's folder (its preview window closed).
#[tauri::command]
pub fn preview_stop(app: tauri::AppHandle, session_id: String) {
    stop_session(&app, &session_id);
}

/// Stop `session_id`'s preview: its address and its watched files.
pub fn stop_session(app: &tauri::AppHandle, session_id: &str) {
    use tauri::Manager;
    if let Some(watches) = app.try_state::<watch::PreviewWatches>() {
        watches.stop(session_id);
    }
    if let Some(server) = app.try_state::<PreviewServer>() {
        server.stop(session_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_name_sessions() {
        assert_eq!(session_for_label("preview-abc"), Some("abc"));
        assert_eq!(session_for_label("preview-"), None);
        assert_eq!(session_for_label("code-abc"), None);
    }

    #[tokio::test]
    async fn the_apps_pages_may_be_framed_by_its_windows() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.html"), "x").unwrap();
        let server = new_server();
        let url = server
            .serve("s", &dir.path().to_string_lossy(), "a.html")
            .await
            .unwrap();
        let r = reqwest::get(url).await.unwrap();
        assert_eq!(
            r.headers()["content-security-policy"],
            crate::protocol_util::FRAME_ANCESTORS_CSP
        );
        server.stop("s");
    }
}
