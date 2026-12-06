//! Searching by rendering pages in a real browser.
//!
//! The transport is the only thing that differs from `proxy::search`: engines
//! contribute a URL and a parser exactly as they do over HTTP, and the same
//! rate limits, cooldowns and rotation apply. What changes is that the page is
//! *rendered* first, which is what gets past a JavaScript bot wall — and what
//! makes this mode a hedge against the next engine to grow one, rather than a
//! fix for one specific engine.

use super::detect::DetectedBrowser;
use super::process::{proxy_args, BrowserProcess};
use super::{cdp, detect};
use crate::proxy::config::{ENGINE_COOLDOWN, RATE_LIMIT_INTERVAL};
use crate::proxy::search::{
    looks_like_bot_challenge, parse_brave_html, parse_ddg_html, parse_startpage_html,
    parse_yahoo_html, reject_if_irrelevant,
};
use crate::proxy::stats::{
    record_engine_result, SearchFailure, SearchFailureKind, SearchStats, StatSink,
};
use crate::proxy::{ProxyConfig, ProxyState, SearchResult};
use log::{info, warn};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, Semaphore};

/// Ceiling on one page render. A proof-of-work interstitial clears in ~2s and
/// an ordinary SERP well under one, so this is generous — it exists to bound a
/// hung page, not to pace anything.
const RENDER_TIMEOUT: Duration = Duration::from_secs(15);

/// How long a launched browser stays warm after its last use.
///
/// Measured: ~0.19s to start but ~1.2 GB resident with tabs open. Next to a
/// 5-18 GB model that is not a background cost worth imposing for a saving
/// this small, so the browser is a guest, not a resident.
const IDLE_SHUTDOWN: Duration = Duration::from_secs(60);

/// One engine in browser mode: how to build its URL and how to read its DOM.
///
/// Deliberately a separate table from `AUTO_ENGINES`. Membership differs —
/// Startpage belongs here and nowhere else — and browser mode must not inherit
/// a removal made for plain-HTTP reasons, which is exactly how it would lose
/// the engine it exists to provide.
pub(crate) struct BrowserEngine {
    /// Stats key, already suffixed. Browser and plain attempts for the same
    /// engine have different success rates, and averaging them would blind the
    /// per-engine table that has diagnosed every search problem so far.
    pub(crate) stats_key: &'static str,
    pub(crate) url: fn(&str, &str) -> String,
    pub(crate) parse: fn(&str) -> Result<Vec<SearchResult>, String>,
}

fn encode(query: &str) -> String {
    urlencoding::encode(query).into_owned()
}

/// Engines browser mode rotates through, verified rendering under Chrome 151
/// on 2026-08-17.
///
/// Startpage leads because it is the one engine the plain rotation cannot
/// reach: when both modes work, browser mode should be returning something
/// `auto` could not.
///
/// Mojeek is absent by evidence rather than oversight — it answers a headless
/// browser with the same hard 403 it gives plain HTTP, naming the *network*,
/// so nothing client-side reaches it. Qwant is absent because its rendered DOM
/// contains nothing the existing selectors match; it would need a parser of
/// its own.
///
/// Bing was removed on 2026-09-19 for the decoy SERPs documented on
/// `AUTO_ENGINES`, having first been checked here rather than assumed: rendered
/// under Chromium 152 it served the *same* first-term decoy as plain HTTP
/// (`Dave Smith comedian far right alt right controversy` -> eight results
/// about the Dave banking app), twice out of two, while every other engine in
/// this table returned real results for the same query on the same runs. A
/// real browser is no cure, so this is not one of the removals browser mode
/// exists to overrule.
pub(crate) const BROWSER_ENGINES: &[BrowserEngine] = &[
    BrowserEngine {
        stats_key: "startpage/browser",
        url: |q, _| format!("https://www.startpage.com/sp/search?query={}", encode(q)),
        parse: parse_startpage_html,
    },
    BrowserEngine {
        stats_key: "brave_html/browser",
        url: |q, recency| {
            let tf = crate::proxy::search::brave_time_filter(recency);
            format!(
                "https://search.brave.com/search?q={}&source=web{}",
                encode(q),
                tf
            )
        },
        parse: parse_brave_html,
    },
    BrowserEngine {
        stats_key: "duckduckgo/browser",
        url: |q, _| format!("https://html.duckduckgo.com/html/?q={}", encode(q)),
        parse: parse_ddg_html,
    },
    BrowserEngine {
        stats_key: "yahoo/browser",
        url: |q, _| format!("https://search.yahoo.com/search?p={}", encode(q)),
        parse: parse_yahoo_html,
    },
];

/// How many pages the browser renders at once.
///
/// One at a time made a batch of searches wait in line: three `web_search`
/// calls sent together took three renders end to end, and the model's
/// `research_url` calls in the same batch waited with them. Each tab is about
/// 100 MB, so a few at once is the most worth spending next to a local model.
const MAX_TABS: usize = 3;

/// How long a page that has finished loading without results gets before it
/// counts as empty. Covers results a script adds after the load event.
const SETTLE_GRACE: Duration = Duration::from_secs(2);

/// [`SETTLE_GRACE`] for a page that looks like a bot wall. Startpage's
/// proof-of-work page clears in about 2 s and then loads the results, so a
/// wall gets longer before it counts as one; a wall that never clears (Brave's
/// captcha) now costs this rather than the whole [`RENDER_TIMEOUT`].
const CHALLENGE_GRACE: Duration = Duration::from_secs(6);

/// How long an engine that answered with an empty page goes to the back of
/// the order. Its page cost a render for nothing, and the next search is
/// likely to get the same page.
const EMPTY_DEMOTION: Duration = Duration::from_secs(90);

/// How long to give a page that has loaded without results, by what it shows.
fn settle_grace(html: &str) -> Duration {
    if looks_like_bot_challenge(html) {
        CHALLENGE_GRACE
    } else {
        SETTLE_GRACE
    }
}

/// A warm browser, or the absence of one.
///
/// Shared across searches so a burst pays the launch cost once. Up to
/// [`MAX_TABS`] renders run in it at once; the mutex covers only choosing,
/// launching and retiring the browser, never a render.
pub(crate) struct BrowserSession {
    slots: Mutex<Slots>,
    tabs: Semaphore,
}

impl Default for BrowserSession {
    fn default() -> Self {
        Self {
            slots: Mutex::new(Slots::default()),
            tabs: Semaphore::new(MAX_TABS),
        }
    }
}

#[derive(Default)]
struct Slots {
    /// The browser new renders go to.
    current: Option<WarmBrowser>,
    /// Browsers no new render goes to (idle too long, launched with another
    /// proxy, or one that failed a render), each closed once the renders
    /// still in it finish.
    retired: Vec<WarmBrowser>,
    next_id: u64,
}

struct WarmBrowser {
    id: u64,
    process: BrowserProcess,
    last_used: Instant,
    /// The proxy flags it was launched with. A browser started before the
    /// proxy setting changed is restarted rather than reused.
    proxy_args: Vec<String>,
    /// Renders running in it now.
    in_flight: usize,
}

impl Slots {
    /// Move `current` to `retired`.
    fn retire_current(&mut self) {
        if let Some(warm) = self.current.take() {
            self.retired.push(warm);
        }
    }

    /// Take out every retired browser no render is using, for closing.
    fn take_closable(&mut self) -> Vec<WarmBrowser> {
        let (idle, busy) = std::mem::take(&mut self.retired)
            .into_iter()
            .partition(|w| w.in_flight == 0);
        self.retired = busy;
        idle
    }

    fn find_mut(&mut self, id: u64) -> Option<&mut WarmBrowser> {
        self.current
            .iter_mut()
            .chain(self.retired.iter_mut())
            .find(|w| w.id == id)
    }
}

async fn close_all(browsers: Vec<WarmBrowser>) {
    for mut warm in browsers {
        warm.process.close().await;
    }
}

impl BrowserSession {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Render `url`, launching or reusing the browser as needed. Also gives
    /// back how long the render took, not counting any wait for a free tab:
    /// the stats time the engine, not the queue.
    async fn render(
        &self,
        browser: &DetectedBrowser,
        proxy_args: &[String],
        url: &str,
        ready: &(dyn Fn(&str) -> bool + Sync),
    ) -> (Result<cdp::RenderOutcome, String>, Duration) {
        let _tab = match self.tabs.acquire().await {
            Ok(permit) => permit,
            Err(_) => {
                return (
                    Err("browser search is shutting down".into()),
                    Duration::ZERO,
                )
            }
        };
        let started = Instant::now();

        let (id, port, to_close) = {
            let mut slots = self.slots.lock().await;
            // Retire a browser that has been idle (see IDLE_SHUTDOWN), or one
            // launched with another proxy: Chrome reads it only at startup.
            if slots.current.as_ref().is_some_and(|w| {
                w.proxy_args != proxy_args
                    || (w.in_flight == 0 && w.last_used.elapsed() > IDLE_SHUTDOWN)
            }) {
                info!("browser search: retiring idle or reconfigured browser");
                slots.retire_current();
            }
            if slots.current.is_none() {
                let process = match BrowserProcess::launch(browser, proxy_args) {
                    Ok(p) => p,
                    Err(e) => return (Err(e), started.elapsed()),
                };
                slots.next_id += 1;
                slots.current = Some(WarmBrowser {
                    id: slots.next_id,
                    process,
                    last_used: Instant::now(),
                    proxy_args: proxy_args.to_vec(),
                    in_flight: 0,
                });
            }
            let warm = slots.current.as_mut().expect("just populated");
            warm.in_flight += 1;
            (warm.id, warm.process.port, slots.take_closable())
        };
        close_all(to_close).await;

        let outcome = cdp::render(port, url, ready, &settle_grace, RENDER_TIMEOUT).await;

        let to_close = {
            let mut slots = self.slots.lock().await;
            if let Some(warm) = slots.find_mut(id) {
                warm.in_flight = warm.in_flight.saturating_sub(1);
                if outcome.is_ok() {
                    warm.last_used = Instant::now();
                }
            }
            if let Err(e) = &outcome {
                // A browser that failed a render is not trusted for the next
                // one: it may have crashed, and a dead port produces the same
                // error forever otherwise. Renders still in it finish first.
                if slots.current.as_ref().is_some_and(|w| w.id == id) {
                    warn!("browser search: render failed ({e}) — retiring the browser");
                    slots.retire_current();
                }
            }
            slots.take_closable()
        };
        close_all(to_close).await;
        (outcome, started.elapsed())
    }

    /// Close the browser if it has sat idle past [`IDLE_SHUTDOWN`]. Returns
    /// whether it did.
    async fn close_if_idle(&self, idle_for: Duration) -> bool {
        let to_close = {
            let mut slots = self.slots.lock().await;
            if !slots
                .current
                .as_ref()
                .is_some_and(|w| w.in_flight == 0 && w.last_used.elapsed() > idle_for)
            {
                return false;
            }
            info!("browser search: closing the idle browser");
            slots.retire_current();
            slots.take_closable()
        };
        close_all(to_close).await;
        true
    }

    /// Release the browser (app shutdown, or the user turning the mode off).
    pub(crate) async fn shutdown(&self) {
        let all = {
            let mut slots = self.slots.lock().await;
            slots.retire_current();
            std::mem::take(&mut slots.retired)
        };
        close_all(all).await;
    }
}

/// Why browser mode could not run, in words a user can act on.
pub(crate) struct BrowserUnavailable {
    pub(crate) reason: String,
    /// Where detection looked, when that was the problem — the difference
    /// between a complaint and a fixable one.
    pub(crate) searched: Vec<String>,
}

/// The engines to try, in order: the rotation from `offset`, with any that
/// just answered with an empty page moved to the back. Moved, not dropped:
/// when every other engine fails, an engine that came back empty for the last
/// query may still answer this one.
fn try_order(offset: usize, recently_empty: impl Fn(&str) -> bool) -> Vec<&'static BrowserEngine> {
    let (fresh, empty): (Vec<_>, Vec<_>) = BROWSER_ENGINES
        .iter()
        .cycle()
        .skip(offset)
        .take(BROWSER_ENGINES.len())
        .partition(|e| !recently_empty(e.stats_key));
    fresh.into_iter().chain(empty).collect()
}

/// Search by rendering each engine in turn.
///
/// Returns `Err(BrowserUnavailable)` when the browser itself is the problem,
/// which the caller turns into a fallback to the plain rotation. Engine-level
/// failures are handled here exactly as they are over HTTP: cool the engine
/// down and try the next.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn search_via_browser(
    session: &BrowserSession,
    state: &ProxyState,
    stats: &SearchStats,
    sink: &dyn StatSink,
    query: &str,
    recency: &str,
    override_path: Option<&str>,
    proxy: Option<&ProxyConfig>,
) -> Result<Result<Vec<SearchResult>, String>, BrowserUnavailable> {
    let proxy_args = proxy_args(proxy).map_err(|reason| BrowserUnavailable {
        reason,
        searched: Vec::new(),
    })?;
    let browser = match detect::detect(override_path) {
        Ok(b) => b,
        Err(failure) => {
            return Err(BrowserUnavailable {
                reason: failure
                    .override_error
                    .unwrap_or_else(|| "No Chrome or Chromium installation was found.".to_string()),
                searched: failure.searched,
            })
        }
    };

    let mut last_error = String::new();
    let mut engine_ran = false;

    // Start at the rotation cursor and wrap, exactly as `search_auto` does.
    // Without this the leading engine answers every search, the others are
    // never exercised, and their stats stay empty — which is how a hedge stops
    // working without anyone noticing.
    let offset = state.take_browser_rotation_offset(BROWSER_ENGINES.len());
    let order = try_order(offset, |key| state.was_recently_empty(key, EMPTY_DEMOTION));

    for engine in order {
        if !state.is_engine_healthy(engine.stats_key, ENGINE_COOLDOWN) {
            continue;
        }
        // Browser mode is more capable than plain HTTP and therefore more able
        // to get the user's address blocked — which is what 150 first-choice
        // attempts a day earned Mojeek. Faster does not mean looser.
        state
            .rate_limit_engine(engine.stats_key, RATE_LIMIT_INTERVAL)
            .await;

        let url = (engine.url)(query, recency);
        let parse = engine.parse;
        // "Ready" is "the parser found results", which is what makes a
        // proof-of-work interstitial work without special handling: the page
        // simply is not ready until it renders results, so a ~2s solve is just
        // a slow load.
        let ready = move |html: &str| parse(html).map(|r| !r.is_empty()).unwrap_or(false);

        let (outcome, took) = session.render(&browser, &proxy_args, &url, &ready).await;
        let elapsed = took.as_millis() as u64;

        let result = match outcome {
            Ok(rendered) if rendered.ready => (engine.parse)(&rendered.html)
                .map_err(|e| SearchFailure::new(SearchFailureKind::Parse, e)),
            Ok(rendered) => {
                // Nothing parsed before the deadline. The same classifier the
                // HTTP path uses decides whether that was a wall or an
                // ordinary empty page.
                if looks_like_bot_challenge(&rendered.html) {
                    Err(SearchFailure::new(
                        SearchFailureKind::RateLimited,
                        format!("{} served an anti-bot challenge", engine.stats_key),
                    ))
                } else {
                    Ok(Vec::new())
                }
            }
            Err(e) => {
                // The browser itself failed. If it failed before any engine
                // produced anything, the whole mode is unavailable and the
                // caller should fall back rather than grind through four more
                // engines against a dead browser.
                if !engine_ran {
                    return Err(BrowserUnavailable {
                        reason: e,
                        searched: Vec::new(),
                    });
                }
                Err(SearchFailure::new(SearchFailureKind::Other, e))
            }
        };

        engine_ran = true;
        // Rendering in a real browser is a better disguise, not a guarantee of
        // honesty: the readiness probe stops as soon as the parser finds
        // results, so a decoy SERP renders "ready" like any other.
        let result = result.and_then(|r| reject_if_irrelevant(engine.stats_key, query, r));
        record_engine_result(stats, sink, engine.stats_key, &result, elapsed, None);

        match result {
            Ok(results) if !results.is_empty() => {
                info!(
                    "browser search: {} returned {} results",
                    engine.stats_key,
                    results.len()
                );
                return Ok(Ok(results));
            }
            Ok(_) => {
                state.note_empty(engine.stats_key);
                last_error = format!("{} returned no results", engine.stats_key);
            }
            Err(e) => {
                state.record_failure(engine.stats_key);
                last_error = e.into();
            }
        }
    }

    Ok(Err(if last_error.is_empty() {
        "All browser search engines are cooling down.".to_string()
    } else {
        format!("All browser search engines failed. Last error: {last_error}")
    }))
}

/// Shared handle so the Tauri layer can own one session for the app's life.
pub(crate) type BrowserSessionHandle = Arc<BrowserSession>;

/// Close the session's browser once it has been idle for [`IDLE_SHUTDOWN`].
/// Without this the idle check ran only when the next search came, so a
/// browser used once stayed up, holding about a gigabyte, until then. Ends
/// when the session is dropped.
pub(crate) fn close_when_idle(session: &BrowserSessionHandle) {
    let session = Arc::downgrade(session);
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(IDLE_SHUTDOWN / 4);
        loop {
            tick.tick().await;
            let Some(session) = session.upgrade() else {
                return;
            };
            session.close_if_idle(IDLE_SHUTDOWN).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every rotation entry must have a parser that works, or the engine is a
    /// guaranteed empty result that still costs a render.
    #[test]
    fn every_engine_parses_its_own_markup() {
        // Minimal markup per engine, mirroring the shapes verified live.
        let fixtures: &[(&str, &str)] = &[
            (
                "startpage/browser",
                r##"<html><body><div class="result"><a class="result-title" href="https://example.com" data-testid="gl-title-link">A title</a><p class="description">A snippet.</p></div></body></html>"##,
            ),
            (
                "brave_html/browser",
                r##"<html><body><div data-type="web"><a href="https://example.com"><div class="search-snippet-title">A title</div></a><div class="generic-snippet">A snippet.</div></div></body></html>"##,
            ),
            (
                "duckduckgo/browser",
                // DDG's parser keys on `.result__body`, not `.result`.
                r##"<html><body><div class="result__body"><a class="result__a" href="https://example.com">A title</a><a class="result__snippet">A snippet.</a></div></body></html>"##,
            ),
            (
                "yahoo/browser",
                r##"<html><body><div class="algo"><h3 class="title"><a href="https://r.search.yahoo.com/x/RU=https%3a%2f%2fexample.com/RK=2">A title</a></h3><div class="compText"><p>A snippet.</p></div></div></body></html>"##,
            ),
        ];

        for engine in BROWSER_ENGINES {
            let html = fixtures
                .iter()
                .find(|(key, _)| *key == engine.stats_key)
                .unwrap_or_else(|| panic!("no fixture for {}", engine.stats_key))
                .1;
            let results = (engine.parse)(html)
                .unwrap_or_else(|e| panic!("{} parser errored: {e}", engine.stats_key));
            assert!(
                !results.is_empty(),
                "{} parsed no results from its own markup",
                engine.stats_key
            );
        }
    }

    /// The suffix is what keeps browser and plain attempts separable in the
    /// stats table that has diagnosed every search problem so far.
    #[test]
    fn every_engine_key_is_browser_suffixed() {
        for engine in BROWSER_ENGINES {
            assert!(
                engine.stats_key.ends_with("/browser"),
                "{} would merge with the plain rotation's stats",
                engine.stats_key
            );
        }
    }

    /// Startpage is the engine this mode exists to provide, so it opens the
    /// rotation — but only as the first search's starting point, since the
    /// cursor moves on afterwards.
    #[test]
    fn startpage_opens_the_rotation() {
        assert_eq!(BROWSER_ENGINES[0].stats_key, "startpage/browser");
    }

    /// The rotation must actually visit every engine as a starting point.
    /// Without this the strongest engine answers every search, the rest are
    /// never exercised, and the mode's whole reason for existing — a path that
    /// still works when one engine falls over — quietly stops being tested.
    #[test]
    fn rotation_starts_each_engine_in_turn() {
        let state = ProxyState::new();
        let len = BROWSER_ENGINES.len();
        let mut seen = std::collections::HashSet::new();
        for _ in 0..len {
            let offset = state.take_browser_rotation_offset(len);
            seen.insert(BROWSER_ENGINES[offset].stats_key);
        }
        assert_eq!(
            seen.len(),
            len,
            "every engine should get a turn at the front; saw {seen:?}"
        );
        // A full lap returns to the start.
        assert_eq!(state.take_browser_rotation_offset(len), 0);
    }

    /// An engine that just came back empty goes last, and the rest keep
    /// their rotation order.
    #[test]
    fn a_recently_empty_engine_goes_last_but_stays() {
        let keys = |order: Vec<&'static BrowserEngine>| -> Vec<&str> {
            order.iter().map(|e| e.stats_key).collect()
        };
        let plain = keys(try_order(1, |_| false));
        assert_eq!(plain[0], BROWSER_ENGINES[1].stats_key);
        assert_eq!(plain.len(), BROWSER_ENGINES.len());

        let demoted = keys(try_order(1, |k| k == BROWSER_ENGINES[1].stats_key));
        assert_eq!(demoted.len(), BROWSER_ENGINES.len());
        assert_eq!(demoted.last(), Some(&BROWSER_ENGINES[1].stats_key));
        let rest: Vec<&str> = plain
            .iter()
            .copied()
            .filter(|k| *k != BROWSER_ENGINES[1].stats_key)
            .collect();
        assert_eq!(&demoted[..demoted.len() - 1], rest.as_slice());
    }

    /// A wall gets longer than an ordinary page before it counts as empty,
    /// so a proof-of-work page has time to clear.
    #[test]
    fn a_wall_gets_longer_to_clear_than_an_empty_page() {
        let wall = "<html><body>Verifying your request... Loading...<script src=\"/anubis/\"></script></body></html>";
        assert_eq!(settle_grace(wall), CHALLENGE_GRACE);
        assert_eq!(
            settle_grace("<html><body>No results</body></html>"),
            SETTLE_GRACE
        );
        assert!(CHALLENGE_GRACE < RENDER_TIMEOUT);
    }

    /// Looked up by key, not by index: the positional form silently started
    /// testing a different engine's filters when Bing left the rotation.
    fn engine(key: &str) -> &'static BrowserEngine {
        BROWSER_ENGINES
            .iter()
            .find(|e| e.stats_key == key)
            .unwrap_or_else(|| panic!("no engine {key}"))
    }

    #[test]
    fn urls_carry_the_query_and_recency_filters() {
        let startpage = (engine("startpage/browser").url)("rust async", "week");
        assert!(startpage.contains("rust%20async") || startpage.contains("rust+async"));

        let brave = (engine("brave_html/browser").url)("rust", "week");
        assert!(brave.contains("tf=pw"), "week filter missing: {brave}");
        let brave_any = (engine("brave_html/browser").url)("rust", "any");
        assert!(
            !brave_any.contains("&tf="),
            "unexpected filter: {brave_any}"
        );
    }
}

#[cfg(test)]
mod integration {
    use super::*;

    struct NoSink;

    impl StatSink for NoSink {
        fn record_engine(&self, _: &str, _: &crate::proxy::stats::EngineStatDelta) {}
        fn record_global(&self, _: &str) {}
        fn lifetime_snapshot(&self) -> Result<crate::proxy::stats::LifetimeStatsSnapshot, String> {
            Err("not used".into())
        }
        fn reset_lifetime(&self) -> Result<(), String> {
            Ok(())
        }
    }

    /// The idle timer closes a browser nothing is using, and leaves a fresh
    /// one alone.
    #[tokio::test]
    #[ignore]
    async fn an_idle_browser_is_closed_without_waiting_for_a_search() {
        let browser = detect::detect(None).expect("a browser must be installed");
        let session = BrowserSession::new();
        assert!(!session.close_if_idle(Duration::ZERO).await, "none running");
        let (outcome, _) = session
            .render(&browser, &[], "data:text/html,<p>hi</p>", &|_: &str| true)
            .await;
        outcome.expect("render");
        assert!(!session.close_if_idle(Duration::from_secs(600)).await);
        assert!(session.close_if_idle(Duration::ZERO).await);
        let slots = session.slots.lock().await;
        assert!(slots.current.is_none() && slots.retired.is_empty());
    }

    /// A page that loads and never shows results counts as empty after
    /// the settle grace, not after the whole render timeout.
    #[tokio::test]
    #[ignore]
    async fn a_loaded_page_without_results_gives_up_early() {
        let browser = detect::detect(None).expect("a browser must be installed");
        let session = BrowserSession::new();
        let started = Instant::now();
        let (outcome, _) = session
            .render(
                &browser,
                &[],
                "data:text/html,<html><body>No results</body></html>",
                &|_: &str| false,
            )
            .await;
        let took = started.elapsed();
        session.shutdown().await;
        let outcome = outcome.expect("render should succeed");
        println!("gave up after {took:?}");
        assert!(!outcome.ready);
        assert!(
            took < SETTLE_GRACE + Duration::from_secs(3),
            "took {took:?}"
        );
    }

    /// Three searches sent at once, as a model's batch sends them: they must
    /// run side by side, each starting on its own engine, and an engine that
    /// answers with nothing must cost seconds, not the render timeout.
    ///
    /// Ignored: needs a browser and the network. Run with
    /// `cargo test --manifest-path src-tauri/Cargo.toml a_batch_of_searches -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn a_batch_of_searches_runs_side_by_side() {
        let session = BrowserSession::new();
        let state = ProxyState::new();
        let stats = SearchStats::new();
        let queries = [
            "rust tokio semaphore example",
            "vulkan llama.cpp performance",
            "sveltekit static adapter fallback",
        ];
        let started = Instant::now();
        let runs = queries.iter().map(|q| {
            let (session, state, stats) = (&session, &state, &stats);
            async move {
                let t = Instant::now();
                let out =
                    search_via_browser(session, state, stats, &NoSink, q, "any", None, None).await;
                let n = match &out {
                    Ok(Ok(r)) => r.len(),
                    _ => 0,
                };
                println!("{q}: {n} results in {:?}", t.elapsed());
                out
            }
        });
        let outs = futures_util::future::join_all(runs).await;
        let total = started.elapsed();
        println!("batch of {} took {total:?}", queries.len());
        for e in stats.snapshot().engines {
            println!(
                "  {}: {} attempts, {} ok, {} ms ok, {} ms failed",
                e.core.engine,
                e.core.attempts,
                e.core.successes,
                e.core.total_latency_ms,
                e.core.total_failure_latency_ms
            );
        }
        session.shutdown().await;

        assert!(
            outs.iter().all(|o| matches!(o, Ok(Ok(r)) if !r.is_empty())),
            "every search should find results"
        );
        // Serial renders of three searches took well over this before.
        assert!(total < Duration::from_secs(20), "batch took {total:?}");
    }

    /// The whole mode, end to end: detect a browser, render Startpage, parse
    /// real results. Startpage specifically, because it is the engine the
    /// plain rotation cannot reach — a pass here is the feature working, not
    /// just the plumbing.
    ///
    /// Ignored: needs a browser and the network. Run with
    /// `cargo test --manifest-path src-tauri/Cargo.toml browser_search_returns -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn browser_search_returns_startpage_results() {
        let browser = detect::detect(None).expect("a browser must be installed");
        let session = BrowserSession::new();
        let engine = &BROWSER_ENGINES[0];
        assert_eq!(engine.stats_key, "startpage/browser");

        let url = (engine.url)("rust async runtime", "any");
        let parse = engine.parse;
        let (outcome, _) = session
            .render(&browser, &[], &url, &move |html: &str| {
                parse(html).map(|r| !r.is_empty()).unwrap_or(false)
            })
            .await;
        let outcome = outcome.expect("render should succeed");

        assert!(
            outcome.ready,
            "Startpage did not render results in time ({} bytes)",
            outcome.html.len()
        );
        let results = (engine.parse)(&outcome.html).expect("parse should succeed");
        println!("startpage returned {} results", results.len());
        for r in results.iter().take(3) {
            println!("  {} | {}", r.title, r.url);
        }
        assert!(results.len() >= 5, "expected a full page of results");
        assert!(
            results.iter().all(|r| r.url.starts_with("http")),
            "every result should carry a real URL"
        );

        // Exercise the real teardown rather than Drop's backstop, and prove it
        // leaves nothing behind — the leak this caught was ten processes and a
        // profile directory surviving an earlier version of this test.
        session.shutdown().await;
        let leftovers: Vec<_> = std::fs::read_dir(std::env::temp_dir())
            .expect("temp dir readable")
            .flatten()
            .filter(|e| {
                // Only this test's: another running app, or an orphan, has
                // its own.
                let mine = format!(
                    "{}{}-",
                    super::super::process::PROFILE_PREFIX,
                    std::process::id()
                );
                e.file_name().to_str().is_some_and(|n| n.starts_with(&mine))
            })
            .collect();
        assert!(
            leftovers.is_empty(),
            "shutdown left {} profile(s) behind",
            leftovers.len()
        );
    }
}
