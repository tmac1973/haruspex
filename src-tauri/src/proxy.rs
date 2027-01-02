//! Web search and page fetching live in `haruspex-services` (see its `proxy`
//! module), so a server with no window searches the same way. This module
//! re-exports it under its old path and adds the window's commands, which
//! read the app's one [`WebHandles`].

pub use haruspex_services::proxy::*;

use std::sync::Arc;
use tauri::Emitter;

/// Tells the window when browser search starts or stops falling back, as
/// the `browser-search-fallback` and `browser-search-fallback-cleared`
/// events.
pub fn fallback_events(app: tauri::AppHandle) -> Arc<dyn Fn(FallbackChange) + Send + Sync> {
    Arc::new(move |change| {
        let _ = match change {
            FallbackChange::Began(state) => app.emit("browser-search-fallback", state),
            FallbackChange::Cleared => app.emit("browser-search-fallback-cleared", ()),
        };
    })
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn proxy_search(
    app: tauri::AppHandle,
    web: tauri::State<'_, WebHandles>,
    query: String,
    provider: Option<String>,
    api_key: Option<String>,
    instance_url: Option<String>,
    recency: Option<String>,
    deep_research: Option<bool>,
    proxy: Option<ProxyConfig>,
    // Settings override for the browser executable; detection runs when None.
    browser_path: Option<String>,
) -> Result<Vec<SearchResult>, String> {
    let req = SearchRequest {
        query,
        provider,
        api_key,
        instance_url,
        recency,
        deep_research,
        proxy,
        browser_path,
    };
    search(&web, req, fallback_events(app).as_ref()).await
}

/// Home's Weather card: what Open-Meteo sends for `url`.
#[tauri::command]
pub async fn weather_fetch(url: String, proxy: Option<ProxyConfig>) -> Result<String, String> {
    haruspex_services::weather::fetch(&url, proxy.as_ref()).await
}

#[tauri::command]
pub async fn proxy_fetch(
    web: tauri::State<'_, WebHandles>,
    url: String,
    caller: Option<String>,
    proxy: Option<ProxyConfig>,
) -> Result<FetchedPage, String> {
    fetch_page(&web.state, url, caller, proxy).await
}

#[tauri::command]
pub fn get_search_stats(web: tauri::State<'_, WebHandles>) -> Result<CombinedSearchStats, String> {
    search_stats(&web)
}

#[tauri::command]
pub fn reset_lifetime_search_stats(web: tauri::State<'_, WebHandles>) -> Result<(), String> {
    web.sink.reset_lifetime()
}

/// Look for a Chromium-family browser to drive for browser-assisted search.
/// Returns the browser, or the places it looked.
#[tauri::command]
pub async fn detect_browser(
    override_path: Option<String>,
) -> Result<browser::DetectedBrowser, browser::detect::BrowserDetectionFailure> {
    haruspex_services::proxy::detect_browser(override_path).await
}

#[tauri::command]
pub async fn proxy_fetch_url_images(
    url: String,
    proxy: Option<ProxyConfig>,
) -> Result<Vec<images::PageImage>, String> {
    images::proxy_fetch_url_images(url, proxy).await
}

#[tauri::command]
pub async fn proxy_image_search(
    query: String,
    max_results: Option<usize>,
    proxy: Option<ProxyConfig>,
) -> Result<Vec<images::ImageSearchResult>, String> {
    images::proxy_image_search(query, max_results, proxy).await
}
