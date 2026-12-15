//! The notebooks' dead-link check lives in `haruspex-services` (see its
//! `notebook_links` module). This module re-exports it and adds the window's
//! commands.

pub use haruspex_services::notebook_links::*;

use crate::db::UserDb;
use crate::proxy::ProxyConfig;

/// Check `urls` (a notebook's links), keep the verdicts, and return them.
#[tauri::command]
pub async fn notebook_links_check(
    state: tauri::State<'_, UserDb>,
    notebook_id: String,
    urls: Vec<String>,
    proxy: Option<ProxyConfig>,
) -> Result<Vec<LinkStatus>, String> {
    check(state.inner(), &notebook_id, urls, proxy.as_ref()).await
}

/// The last verdicts for a notebook's links.
#[tauri::command]
pub async fn notebook_link_status_get(
    state: tauri::State<'_, UserDb>,
    notebook_id: String,
) -> Result<Vec<LinkStatus>, String> {
    let db = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || db.notebook_link_status_get(&notebook_id))
        .await
        .map_err(|e| format!("link task panicked: {e}"))?
}
