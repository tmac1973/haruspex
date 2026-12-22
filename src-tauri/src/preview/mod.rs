//! The Code tab's web preview window: a session's folder served on loopback
//! HTTP by `haruspex_services::preview`, for its preview window (`/preview`)
//! and for the Playwright MCP server. What stays here is the window's: the
//! commands, the reload watcher (`watch`), the window's picture
//! (`snapshot`) and stopping a session's preview when its window closes.
//!
//! A browser on Remote control has no such window: its pages are served apart,
//! on the owner API's address ([`BrowserPreviews`]), as `haruspex-server`
//! serves them.

pub mod snapshot;
pub mod watch;

use haruspex_services::preview::PageAction;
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

/// One line a previewed page logged.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct PreviewConsoleEntry {
    /// `log`, `info`, `warn`, `error` or `debug`.
    pub level: String,
    pub text: String,
}

/// What `preview_console` hands back: what the session's page logged since
/// it last loaded.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct PreviewConsole {
    /// The page, relative to the session's folder; empty until one loaded.
    pub page: String,
    pub loads: u32,
    pub entries: Vec<PreviewConsoleEntry>,
    /// Lines past the ones kept.
    pub dropped: u32,
}

/// The preview server the app manages: its pages may be framed by the
/// app's own windows, and carry the console bridge.
pub fn new_server() -> PreviewServer {
    PreviewServer::new(crate::protocol_util::FRAME_ANCESTORS_CSP).with_console()
}

/// The pages a browser on Remote control opens, and those of a turn no window
/// started. Apart from the windows' server: no window closing ends one, so a
/// session's address lasts a day unused, and the pages carry no script of ours.
pub struct BrowserPreviews(pub PreviewServer);

impl Default for BrowserPreviews {
    fn default() -> Self {
        let day = std::time::Duration::from_secs(24 * 60 * 60);
        Self(PreviewServer::default().with_idle_limit(day))
    }
}

/// The session id a preview window's label names: `preview-<id>`.
pub fn session_for_label(label: &str) -> Option<&str> {
    label.strip_prefix("preview-").filter(|s| !s.is_empty())
}

/// The label of `session_id`'s preview window (`#lib/preview/open.ts`).
pub fn label_for_session(session_id: &str) -> String {
    format!("preview-{session_id}")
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

/// What `session_id`'s page logged since it last loaded.
#[tauri::command]
pub fn preview_console(
    server: tauri::State<'_, PreviewServer>,
    session_id: String,
) -> Result<PreviewConsole, String> {
    let log = server
        .console(&session_id)
        .ok_or("No preview window is open for this session: call show_preview first.")?;
    Ok(PreviewConsole {
        page: log.page,
        loads: log.loads,
        entries: log
            .entries
            .into_iter()
            .map(|e| PreviewConsoleEntry {
                level: e.level,
                text: e.text,
            })
            .collect(),
        dropped: log.dropped,
    })
}

/// What `preview_act` hands back.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct PreviewActed {
    /// What the page did, or its text for `read`.
    pub text: String,
    /// The page the action took the window to, relative to the session's
    /// folder.
    pub page: Option<String>,
}

/// How long the page has to take an action and answer.
const ACT_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Read or work `session_id`'s page in its preview window, once it has
/// loaded (`preview_read`, `preview_act`).
#[tauri::command]
pub async fn preview_act(
    app: tauri::AppHandle,
    server: tauri::State<'_, PreviewServer>,
    session_id: String,
    action: PageAction,
) -> Result<PreviewActed, String> {
    action.check()?;
    use tauri::Manager;
    let label = label_for_session(&session_id);
    if app.get_webview_window(&label).is_none() {
        return Err(snapshot::no_window());
    }
    snapshot::loaded(&app, &label).await?;
    let acted = server.act(&session_id, &action, ACT_WAIT).await?;
    if !acted.reply.ok {
        return Err(acted.reply.text);
    }
    Ok(PreviewActed {
        text: acted.reply.text,
        page: acted.page,
    })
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
    if let Some(frames) = app.try_state::<snapshot::PreviewFrames>() {
        frames.forget(&label_for_session(session_id));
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
        assert_eq!(session_for_label(&label_for_session("abc")), Some("abc"));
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
