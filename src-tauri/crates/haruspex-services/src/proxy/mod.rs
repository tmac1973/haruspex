//! Network egress for the agent: web search (multi-engine with rotation,
//! caching, and rate limiting), page fetching with text extraction, and
//! image search. Split by concern: `config` (tunables + `ProxyConfig`),
//! `state` (`ProxyState` caches/rate-limit/rotation), `search` (engine
//! backends), `extract`/`paywall`/`images` (page content), `bypass`
//! (user proxy), `stats` (session counters + the `StatSink` persistence
//! seam), `browser` (driving an installed Chrome/Chromium for the engines
//! that now require JS execution). This file holds the Tauri commands and
//! orchestration only.

pub mod browser;
mod bypass;
mod child_env;
mod config;
mod extract;
pub mod images;
mod paywall;
mod public_dns;
mod relevance;
mod search;
mod state;
pub mod stats;

use log::{info, warn};
use serde::Serialize;
use std::future::Future;
use std::sync::Arc;
use std::time::Instant;

pub use bypass::ProxyUse;
pub use bypass::{apply_proxy, apply_proxy_with};
pub use child_env::proxy_env;
pub use config::ProxyConfig;
use config::RATE_LIMIT_INTERVAL;
use extract::fetch_and_extract;
pub use extract::FetchedPage;
pub use extract::{
    build_fetch_client, public_only_resolver, validate_url, validating_redirect_policy, with_cause,
    USER_AGENT,
};
use search::{search_auto, search_brave, search_duckduckgo, search_searxng};
pub use state::ProxyState;
use stats::{
    record_engine_result, record_global_both, GlobalCounter, SearchFailure, SearchStats, StatSink,
};

#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct SearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

/// Run one engine call with timing and per-engine stat recording — the
/// shared telemetry skeleton for every non-auto `proxy_search` arm.
async fn timed_search<F>(
    stats: &SearchStats,
    sink: &dyn StatSink,
    engine: &str,
    call: F,
) -> Result<Vec<SearchResult>, String>
where
    F: Future<Output = Result<Vec<SearchResult>, SearchFailure>>,
{
    let start = Instant::now();
    let result = call.await;
    let elapsed = start.elapsed().as_millis() as u64;
    record_engine_result(stats, sink, engine, &result, elapsed, None);
    result.map_err(Into::into)
}

// Tauri commands

/// Where the Brave Search key is kept in the secret store.
const BRAVE_KEY: &str = "brave:key";

/// What lives as long as the app and every search shares: the caches and
/// rate limits, the session's and the database's counters, and the browser
/// that browser-assisted search drives. The desktop app keeps one as state;
/// a server builds its own.
#[derive(Clone)]
pub struct WebHandles {
    pub state: Arc<ProxyState>,
    pub stats: Arc<SearchStats>,
    pub sink: Arc<dyn StatSink>,
    pub session: BrowserSessionHandle,
}

impl WebHandles {
    /// Fresh caches and counters over `sink`, with a browser session whose
    /// idle timer runs on `rt`.
    pub fn new(sink: Arc<dyn StatSink>, rt: &tokio::runtime::Handle) -> Self {
        Self {
            state: Arc::new(ProxyState::new()),
            stats: Arc::new(SearchStats::new()),
            sink,
            session: browser_session(rt),
        }
    }
}

/// Browser-assisted search began or stopped standing in for the plain
/// rotation. Told once per change, so the window shows one notice.
#[derive(Clone, Debug)]
pub enum FallbackChange {
    Began(BrowserFallbackState),
    Cleared,
}

/// One search, as the window's `proxy_search` command takes it.
#[derive(Clone, Debug, Default)]
pub struct SearchRequest {
    pub query: String,
    pub provider: Option<String>,
    pub api_key: Option<String>,
    pub instance_url: Option<String>,
    pub recency: Option<String>,
    pub deep_research: Option<bool>,
    pub proxy: Option<ProxyConfig>,
    /// Settings override for the browser executable; detection runs when
    /// None.
    pub browser_path: Option<String>,
}

/// Run one search with `web`'s caches and counters. `on_fallback` hears when
/// browser search starts or stops falling back.
pub async fn search(
    web: &WebHandles,
    req: SearchRequest,
    on_fallback: &(dyn Fn(FallbackChange) + Send + Sync),
) -> Result<Vec<SearchResult>, String> {
    let SearchRequest {
        query,
        provider,
        api_key,
        instance_url,
        recency,
        deep_research,
        proxy,
        browser_path,
    } = req;
    let (state, stats, session) = (&*web.state, &*web.stats, &web.session);
    let sink: &dyn StatSink = web.sink.as_ref();
    record_global_both(stats, sink, GlobalCounter::Query);

    // Check cache
    let cache_key = format!("{}:{}", query, recency.as_deref().unwrap_or("any"));
    if let Some(cached) = state.get_cached_search(&cache_key) {
        info!("Search cache hit");
        record_global_both(stats, sink, GlobalCounter::CacheHit);
        return Ok(cached);
    }

    let provider = provider.as_deref().unwrap_or("duckduckgo");
    let recency = recency.as_deref().unwrap_or("any");
    let deep_research = deep_research.unwrap_or(false);
    let proxy_ref = proxy.as_ref();

    let results = match provider {
        "brave" => {
            // Inline only where no secret store works; otherwise it is kept
            // under `brave:key` and never crosses from the webview.
            let stored = match api_key.filter(|k| !k.is_empty()) {
                Some(k) => k,
                None => crate::secrets::get(BRAVE_KEY).await?.unwrap_or_default(),
            };
            let key = stored.as_str();
            if key.is_empty() {
                return Err("Brave Search API key not configured".to_string());
            }
            info!("Searching Brave (recency: {})", recency);
            timed_search(
                stats,
                sink,
                "brave",
                search_brave(&query, key, recency, proxy_ref),
            )
            .await?
        }
        "searxng" => {
            // The TS caller always resolves this to `DEFAULT_SEARXNG_URL`, so a
            // missing/empty value is a misconfiguration rather than a default to
            // paper over here (audit X5; mirrors the Brave key check above).
            let url = instance_url.as_deref().unwrap_or("");
            if url.is_empty() {
                return Err("SearXNG instance URL not configured".to_string());
            }
            info!(
                "Searching SearXNG ({}) (recency: {})",
                crate::text_util::url_for_log(url),
                recency
            );
            timed_search(
                stats,
                sink,
                "searxng",
                search_searxng(&query, url, recency, proxy_ref),
            )
            .await?
        }
        "browser" => {
            info!("Browser-assisted search (recency: {})", recency);
            match browser::search::search_via_browser(
                session,
                state,
                stats,
                sink,
                &query,
                recency,
                browser_path.as_deref(),
                proxy_ref,
            )
            .await
            {
                Ok(result) => {
                    if state.clear_browser_fallback() {
                        on_fallback(FallbackChange::Cleared);
                    }
                    result?
                }
                Err(unavailable) => {
                    // Loud, not silent: a mode that has quietly been using the
                    // standard rotation for a week must not look healthy. The
                    // event fires on transition only — a research turn issues
                    // dozens of searches, and dozens of identical toasts is how
                    // people learn to ignore them.
                    warn!(
                        "browser search unavailable ({}) — falling back to the standard rotation. Searched: {}",
                        unavailable.reason,
                        if unavailable.searched.is_empty() {
                            "(browser already found)".to_string()
                        } else {
                            unavailable.searched.join(", ")
                        }
                    );
                    record_global_both(stats, sink, GlobalCounter::BrowserFallback);
                    if state.begin_browser_fallback(&unavailable.reason) {
                        on_fallback(FallbackChange::Began(BrowserFallbackState {
                            reason: unavailable.reason.clone(),
                            searched: unavailable.searched.clone(),
                        }));
                    }
                    search_auto(
                        state,
                        stats,
                        sink,
                        &query,
                        recency,
                        deep_research,
                        proxy_ref,
                    )
                    .await?
                }
            }
        }
        "auto" => {
            info!(
                "Auto-searching ({} chars, recency: {}, deep_research: {})",
                query.chars().count(),
                recency,
                deep_research
            );
            search_auto(
                state,
                stats,
                sink,
                &query,
                recency,
                deep_research,
                proxy_ref,
            )
            .await?
        }
        _ => {
            state
                .rate_limit_engine("duckduckgo", RATE_LIMIT_INTERVAL)
                .await;
            info!("Searching DDG (recency: {})", recency);
            timed_search(
                stats,
                sink,
                "duckduckgo",
                search_duckduckgo(&query, recency, proxy_ref),
            )
            .await?
        }
    };

    if results.is_empty() {
        // Not cached: an engine that is quietly refusing us also answers with
        // nothing, and the same search may work in a minute.
        warn!("Search returned no results");
    } else {
        state.cache_search(&cache_key, &results);
    }
    Ok(results)
}

/// The shared browser handle. Constructing it does not launch anything — the
/// browser starts on the first browser-mode search and quits after an idle
/// period, timed on `rt`.
pub fn browser_session(rt: &tokio::runtime::Handle) -> BrowserSessionHandle {
    // Collect browsers and profiles a previous run left behind. Nothing else
    // ever will, and each is hundreds of megabytes. Off the startup path: it
    // reads every process's command line.
    std::thread::spawn(|| {
        browser::process::sweep_orphaned_browsers();
        browser::process::sweep_stale_profiles();
    });
    let session = std::sync::Arc::new(browser::search::BrowserSession::new());
    browser::search::close_when_idle(&session, rt);
    session
}

/// Shared browser handle. Re-exported so the app's exit handler can stop the
/// browser alongside the sidecars without reaching into the module.
pub type BrowserSessionHandle = browser::search::BrowserSessionHandle;

/// Surfaced when browser-assisted search cannot run and the plain rotation is
/// standing in for it. Carries where detection looked, because "not found"
/// alone leaves the user with nothing to act on.
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct BrowserFallbackState {
    pub reason: String,
    pub searched: Vec<String>,
}

#[derive(Serialize, ts_rs::TS)]
#[ts(export)]
pub struct CombinedSearchStats {
    pub session: stats::SessionStatsSnapshot,
    pub lifetime: stats::LifetimeStatsSnapshot,
    /// The last [`DAILY_STATS_DAYS`] days, for spotting an engine that broke.
    pub daily: stats::DailyStatsSnapshot,
}

/// How many days the Stats tab's per-day table covers.
const DAILY_STATS_DAYS: u32 = 14;

/// The session's, the database's and the last fortnight's search counters.
pub fn search_stats(web: &WebHandles) -> Result<CombinedSearchStats, String> {
    let session = web.stats.snapshot();
    let lifetime = web.sink.lifetime_snapshot()?;
    let daily = web.sink.daily_snapshot(DAILY_STATS_DAYS)?;
    Ok(CombinedSearchStats {
        session,
        lifetime,
        daily,
    })
}

/// Look for a Chromium-family browser to drive for browser-assisted search.
///
/// Returns the browser on success, or the list of places it looked — a bare
/// "not found" makes the Settings page useless for diagnosing why, and the
/// answer is usually "it's installed somewhere unusual", which the list makes
/// obvious.
///
/// Runs the search on a blocking thread: it stats a dozen paths and executes
/// `--version` on the hits, which is filesystem and process work, not async
/// work, and doing it on the async runtime would stall other egress.
pub async fn detect_browser(
    override_path: Option<String>,
) -> Result<browser::DetectedBrowser, browser::detect::BrowserDetectionFailure> {
    tokio::task::spawn_blocking(move || browser::detect(override_path.as_deref()))
        .await
        .unwrap_or_else(|e| {
            Err(browser::detect::BrowserDetectionFailure {
                searched: Vec::new(),
                override_error: Some(format!("browser detection task failed: {e}")),
            })
        })
}

/// Fetch a page and extract its text, through `state`'s cache.
pub async fn fetch_page(
    state: &ProxyState,
    url: String,
    caller: Option<String>,
    proxy: Option<ProxyConfig>,
) -> Result<extract::FetchedPage, String> {
    // Tag for the log line so we can distinguish fetch_url calls (raw page
    // text returned to the main agent) from research_url calls (page goes
    // through a sub-agent extractor before its findings reach the main agent).
    let caller_tag = caller.as_deref().unwrap_or("fetch_url");

    // Check cache
    if let Some(cached) = state.get_cached_fetch(&url) {
        info!(
            "Fetch cache hit ({}) for: {}",
            caller_tag,
            crate::text_util::url_for_log(&url)
        );
        return Ok(cached);
    }

    info!(
        "Fetching URL ({}): {}",
        caller_tag,
        crate::text_util::url_for_log(&url)
    );
    let content = fetch_and_extract(&url, proxy.as_ref()).await?;

    state.cache_fetch(&url, &content);
    Ok(content)
}

/// Implementation of `haruspex_core::tools::native::web::WebResearchService`
/// backed by `proxy`'s search engines, page extractor, and caches. It reads
/// Settings → Network and the search settings from `db` on every call.
pub struct ProxyWebResearchService {
    db: crate::db::InstanceDb,
    web: WebHandles,
    on_fallback: Arc<dyn Fn(FallbackChange) + Send + Sync>,
}

impl ProxyWebResearchService {
    pub fn new(
        db: crate::db::InstanceDb,
        web: WebHandles,
        on_fallback: Arc<dyn Fn(FallbackChange) + Send + Sync>,
    ) -> Self {
        Self {
            db,
            web,
            on_fallback,
        }
    }

    /// The proxy web research goes through, read from Settings → Network.
    fn search_proxy(&self) -> Option<ProxyConfig> {
        let integrations = haruspex_core::settings::get_section_value(
            &self.db,
            haruspex_core::settings::SettingsSection::Integrations,
        )
        .ok()
        .flatten()?;
        search_proxy_from_settings(&integrations)
    }
}

/// Settings → Network's proxy, read from `db`: what Haruspex's own
/// requests to the internet go through.
pub fn network_proxy(db: &crate::db::InstanceDb) -> Option<ProxyConfig> {
    haruspex_core::settings::get_section_value(
        db,
        haruspex_core::settings::SettingsSection::Integrations,
    )
    .ok()
    .flatten()
    .and_then(|v| v.get("proxy").cloned())
    .and_then(|v| serde_json::from_value::<ProxyConfig>(v).ok())
}

/// The search proxy, as `getSearchProxy` in `stores/settings/integrations.ts`
/// decides it: `searchProxy.mode` "network" means "the same as the network
/// proxy", and anything else is the search proxy's own setting. Read as a
/// plain `ProxyConfig`, "network" is an unknown mode and so no proxy at all.
fn search_proxy_from_settings(integrations: &serde_json::Value) -> Option<ProxyConfig> {
    let search = integrations.get("searchProxy");
    let follows_network = search
        .and_then(|s| s.get("mode"))
        .and_then(|m| m.as_str())
        .is_none_or(|m| m == "network");
    let chosen = if follows_network {
        integrations.get("proxy")
    } else {
        search
    };
    chosen.and_then(|v| serde_json::from_value::<ProxyConfig>(v.clone()).ok())
}

#[async_trait::async_trait]
impl haruspex_core::tools::native::web::WebResearchService for ProxyWebResearchService {
    async fn search(
        &self,
        query: &str,
        recency: Option<&str>,
        deep: bool,
    ) -> Result<Vec<haruspex_core::tools::native::web::WebSearchHit>, String> {
        let integrations = haruspex_core::settings::get_section_value(
            &self.db,
            haruspex_core::settings::SettingsSection::Integrations,
        )
        .ok()
        .flatten();
        let provider = integrations
            .as_ref()
            .and_then(|v| v.get("searchProvider"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .or_else(|| Some("auto".to_string()));
        let instance_url = integrations
            .as_ref()
            .and_then(|v| v.get("searxngUrl"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let default_recency = integrations
            .as_ref()
            .and_then(|v| v.get("searchRecency"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let browser_path = integrations
            .as_ref()
            .and_then(|v| v.get("browserPath"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        let proxy_cfg = integrations.as_ref().and_then(search_proxy_from_settings);

        let results = search(
            &self.web,
            SearchRequest {
                query: query.to_string(),
                provider,
                api_key: None,
                instance_url,
                recency: recency.map(|s| s.to_string()).or(default_recency),
                deep_research: Some(deep),
                proxy: proxy_cfg,
                browser_path,
            },
            self.on_fallback.as_ref(),
        )
        .await?;

        Ok(results
            .into_iter()
            .map(|r| haruspex_core::tools::native::web::WebSearchHit {
                title: r.title,
                url: r.url,
                snippet: r.snippet,
            })
            .collect())
    }

    async fn fetch_url(
        &self,
        url: &str,
    ) -> Result<haruspex_core::tools::native::web::WebFetchedPage, String> {
        let proxy_cfg = self.search_proxy();

        let page = fetch_page(
            &self.web.state,
            url.to_string(),
            Some("fetch_url".into()),
            proxy_cfg,
        )
        .await?;
        Ok(haruspex_core::tools::native::web::WebFetchedPage {
            url: url.to_string(),
            title: None,
            text: page.text,
        })
    }

    async fn fetch_document(&self, url: &str) -> Result<String, String> {
        // The network proxy, as the window's `proxy_fetch` callers pass it
        // for a feed: never the search proxy.
        let proxy_cfg = network_proxy(&self.db);

        let page = fetch_page(
            &self.web.state,
            url.to_string(),
            Some("job-feed".into()),
            proxy_cfg,
        )
        .await?;
        Ok(page.text)
    }

    async fn page_images(&self, url: &str) -> Result<Vec<serde_json::Value>, String> {
        let found = images::proxy_fetch_url_images(url.to_string(), self.search_proxy()).await?;
        to_json_list(&found)
    }

    async fn image_search(
        &self,
        query: &str,
        max_results: usize,
    ) -> Result<Vec<serde_json::Value>, String> {
        let found =
            images::proxy_image_search(query.to_string(), Some(max_results), self.search_proxy())
                .await?;
        to_json_list(&found)
    }
}

/// `items` as the JSON the model is shown, one value each.
fn to_json_list<T: serde::Serialize>(items: &[T]) -> Result<Vec<serde_json::Value>, String> {
    items
        .iter()
        .map(|item| serde_json::to_value(item).map_err(|e| e.to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use stats::{EngineStatDelta, LifetimeStatsSnapshot, SearchFailureKind};

    use std::sync::Mutex;

    /// Records which engines the lifetime store was told about.
    #[derive(Default)]
    struct RecordingSink {
        engines: Mutex<Vec<String>>,
    }

    impl StatSink for RecordingSink {
        fn record_engine(&self, engine: &str, _delta: &EngineStatDelta) {
            self.engines.lock().unwrap().push(engine.to_string());
        }
        fn record_global(&self, _counter: &str) {}
        fn lifetime_snapshot(&self) -> Result<LifetimeStatsSnapshot, String> {
            Err("not used".to_string())
        }
        fn reset_lifetime(&self) -> Result<(), String> {
            Ok(())
        }
    }

    fn hit() -> SearchResult {
        SearchResult {
            title: "t".to_string(),
            url: "https://example.com".to_string(),
            snippet: "s".to_string(),
        }
    }

    fn engine_stats(stats: &SearchStats, engine: &str) -> stats::EngineSessionStats {
        stats
            .snapshot()
            .engines
            .into_iter()
            .find(|e| e.core.engine == engine)
            .expect("engine was recorded")
    }

    #[tokio::test]
    async fn a_timed_search_with_results_counts_as_a_success_on_both_stores() {
        let stats = SearchStats::new();
        let sink = RecordingSink::default();
        let out = timed_search(&stats, &sink, "brave", async { Ok(vec![hit()]) }).await;
        assert_eq!(out.unwrap().len(), 1);
        let e = engine_stats(&stats, "brave");
        assert_eq!(e.core.attempts, 1);
        assert_eq!(e.core.successes, 1);
        assert_eq!(*sink.engines.lock().unwrap(), vec!["brave".to_string()]);
    }

    #[tokio::test]
    async fn a_timed_search_with_no_results_returns_ok_but_records_an_empty_failure() {
        let stats = SearchStats::new();
        let sink = RecordingSink::default();
        let out = timed_search(&stats, &sink, "searxng", async { Ok(Vec::new()) }).await;
        assert!(out.unwrap().is_empty());
        let e = engine_stats(&stats, "searxng");
        assert_eq!(e.core.successes, 0);
        assert_eq!(e.failures_by_kind.get(&SearchFailureKind::Empty), Some(&1));
    }

    #[tokio::test]
    async fn a_timed_search_failure_returns_its_message_and_records_its_kind() {
        let stats = SearchStats::new();
        let sink = RecordingSink::default();
        let out = timed_search(&stats, &sink, "duckduckgo", async {
            Err(SearchFailure::new(
                SearchFailureKind::RateLimited,
                "captcha wall",
            ))
        })
        .await;
        assert_eq!(out.unwrap_err(), "captcha wall");
        let e = engine_stats(&stats, "duckduckgo");
        assert_eq!(e.core.attempts, 1);
        assert_eq!(
            e.failures_by_kind.get(&SearchFailureKind::RateLimited),
            Some(&1)
        );
        assert_eq!(sink.engines.lock().unwrap().len(), 1);
    }

    fn proxy_url(integrations: serde_json::Value) -> Option<String> {
        search_proxy_from_settings(&integrations).map(|p| format!("{}:{}", p.mode, p.url))
    }

    #[test]
    fn web_research_follows_the_network_proxy_unless_search_has_its_own() {
        let network = serde_json::json!({ "mode": "manual", "url": "http://corp:3128" });
        // "network" is the search proxy's way of saying "the same as the network one".
        assert_eq!(
            proxy_url(serde_json::json!({
                "proxy": network,
                "searchProxy": { "mode": "network", "url": "" }
            })),
            Some("manual:http://corp:3128".into())
        );
        // No search proxy stored yet: the default is to follow the network.
        assert_eq!(
            proxy_url(serde_json::json!({ "proxy": network })),
            Some("manual:http://corp:3128".into())
        );
        // Its own setting wins, including "none" while the network has one.
        assert_eq!(
            proxy_url(serde_json::json!({
                "proxy": network,
                "searchProxy": { "mode": "manual", "url": "socks5://tor:9050" }
            })),
            Some("manual:socks5://tor:9050".into())
        );
        assert_eq!(
            proxy_url(serde_json::json!({
                "proxy": network,
                "searchProxy": { "mode": "none", "url": "" }
            })),
            Some("none:".into())
        );
    }
}
