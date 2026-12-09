//! Shared mutable proxy state: per-engine rate limiting, failure
//! cooldowns, the search/fetch caches, and the auto-rotation cursor.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::config::{AUTO_ENGINES, FETCH_CACHE_TTL, SEARCH_CACHE_TTL};
use super::SearchResult;
use crate::sync_util::LockExt;

struct CacheEntry<T> {
    value: T,
    expires_at: Instant,
}

pub struct ProxyState {
    last_search_time: Mutex<HashMap<String, Instant>>,
    engine_failures: Mutex<HashMap<String, Instant>>,
    search_cache: Mutex<HashMap<String, CacheEntry<Vec<SearchResult>>>>,
    fetch_cache: Mutex<HashMap<String, CacheEntry<super::extract::FetchedPage>>>,
    /// Index of the next engine to try first in auto-rotation. Incremented
    /// after each successful search so we round-robin through the engines
    /// instead of always starting with the same one.
    auto_rotation_cursor: Mutex<usize>,
    /// Reason browser-assisted search is currently falling back to the plain
    /// rotation, or None when it is working. Holds the reason rather than a
    /// bool so a *changed* reason re-notifies — "Chrome vanished" and "Chrome
    /// crashed" are different problems.
    browser_fallback: Mutex<Option<String>>,
    /// Rotation cursor for browser-assisted search. Separate from the auto
    /// cursor because the two modes rotate different engine lists, and sharing
    /// one index would make each mode's starting point depend on how often the
    /// other ran.
    browser_rotation_cursor: Mutex<usize>,
    /// When each engine last answered with an empty page (browser mode).
    engine_empties: Mutex<HashMap<String, Instant>>,
}

impl Default for ProxyState {
    fn default() -> Self {
        Self::new()
    }
}

impl ProxyState {
    pub fn new() -> Self {
        Self {
            last_search_time: Mutex::new(HashMap::new()),
            engine_failures: Mutex::new(HashMap::new()),
            search_cache: Mutex::new(HashMap::new()),
            fetch_cache: Mutex::new(HashMap::new()),
            auto_rotation_cursor: Mutex::new(0),
            browser_fallback: Mutex::new(None),
            browser_rotation_cursor: Mutex::new(0),
            engine_empties: Mutex::new(HashMap::new()),
        }
    }

    /// Get the rotation order: starts at the cursor and wraps around so
    /// every engine is tried once. Does NOT advance the cursor — call
    /// advance_rotation_cursor() after a successful search.
    pub(super) fn rotation_order(&self) -> Vec<&'static str> {
        let cursor = *self.auto_rotation_cursor.lock_or_recover();
        let n = AUTO_ENGINES.len();
        (0..n).map(|i| AUTO_ENGINES[(cursor + i) % n]).collect()
    }

    pub(super) fn advance_rotation_cursor(&self) {
        let mut cursor = self.auto_rotation_cursor.lock_or_recover();
        *cursor = (*cursor + 1) % AUTO_ENGINES.len();
    }

    pub(super) async fn rate_limit_engine(&self, engine: &str, interval: Duration) {
        // Reserve the next available slot under the lock, then sleep outside
        // it. The previous version did std::thread::sleep while holding the
        // guard, which blocked a tokio worker thread for up to 6 s and
        // serialized searches across *all* engines (they share the one map).
        let wait = {
            let mut last_times = self.last_search_time.lock_or_recover();
            let now = Instant::now();
            let next = match last_times.get(engine) {
                Some(last) => (*last + interval).max(now),
                None => now,
            };
            last_times.insert(engine.to_string(), next);
            next - now
        };
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }

    /// Index browser mode should try first for a new search, over a rotation
    /// of `len` engines. Moves the cursor on as it reads it.
    ///
    /// Rotating matters more here than it looks. Without it the first engine
    /// answers every search — and since it is the strongest one, it always
    /// succeeds, so the others are never exercised and their stats stay
    /// empty. That is precisely the state in which "the standard rotation has
    /// a backup" stops being true without anyone noticing.
    ///
    /// Taken at the start, not advanced at the end: searches the model sends
    /// together run at the same time, and a cursor that moves only when one
    /// finishes would start them all on the same engine, where its rate limit
    /// spaces them out one by one.
    pub(super) fn take_browser_rotation_offset(&self, len: usize) -> usize {
        if len == 0 {
            return 0;
        }
        let mut cursor = self.browser_rotation_cursor.lock_or_recover();
        let offset = *cursor % len;
        *cursor = (offset + 1) % len;
        offset
    }

    /// Note that `engine` answered with nothing a parser could read.
    ///
    /// Kept apart from `record_failure`: an empty page is often a real answer
    /// to an odd query, so it moves the engine to the back of the next
    /// searches' order rather than out of them.
    pub(super) fn note_empty(&self, engine: &str) {
        self.engine_empties
            .lock_or_recover()
            .insert(engine.to_string(), Instant::now());
    }

    /// Whether `engine` answered with nothing within the last `window`.
    pub(super) fn was_recently_empty(&self, engine: &str, window: Duration) -> bool {
        self.engine_empties
            .lock_or_recover()
            .get(engine)
            .is_some_and(|at| at.elapsed() < window)
    }

    /// Note that browser-assisted search could not run. Returns true only on the
    /// *transition* into the degraded state, or when the reason changes.
    ///
    /// The distinction is the whole point: a research turn issues dozens of
    /// searches, and a notification per search is how people learn to ignore
    /// notifications. The persistent card carries the ongoing state; the event
    /// only marks the moment it started.
    pub(super) fn begin_browser_fallback(&self, reason: &str) -> bool {
        let mut current = self.browser_fallback.lock_or_recover();
        if current.as_deref() == Some(reason) {
            return false;
        }
        *current = Some(reason.to_string());
        true
    }

    /// Note that browser-assisted search worked. Returns true if it had been
    /// degraded, so the caller can clear the card. Recovery is deliberately
    /// quiet — the card simply goes away.
    pub(super) fn clear_browser_fallback(&self) -> bool {
        self.browser_fallback.lock_or_recover().take().is_some()
    }

    pub(super) fn record_failure(&self, engine: &str) {
        let mut failures = self.engine_failures.lock_or_recover();
        failures.insert(engine.to_string(), Instant::now());
    }

    pub(super) fn is_engine_healthy(&self, engine: &str, cooldown: Duration) -> bool {
        let failures = self.engine_failures.lock_or_recover();
        match failures.get(engine) {
            Some(failed_at) => failed_at.elapsed() >= cooldown,
            None => true,
        }
    }

    pub(super) fn get_cached_search(&self, query: &str) -> Option<Vec<SearchResult>> {
        let cache = self.search_cache.lock_or_recover();
        cache.get(query).and_then(|entry| {
            if entry.expires_at > Instant::now() {
                Some(entry.value.clone())
            } else {
                None
            }
        })
    }

    pub(super) fn cache_search(&self, query: &str, results: &[SearchResult]) {
        let mut cache = self.search_cache.lock_or_recover();
        cache.insert(
            query.to_string(),
            CacheEntry {
                value: results.to_vec(),
                expires_at: Instant::now() + SEARCH_CACHE_TTL,
            },
        );
    }

    pub(super) fn get_cached_fetch(&self, url: &str) -> Option<super::extract::FetchedPage> {
        let cache = self.fetch_cache.lock_or_recover();
        cache.get(url).and_then(|entry| {
            if entry.expires_at > Instant::now() {
                Some(entry.value.clone())
            } else {
                None
            }
        })
    }

    pub(super) fn cache_fetch(&self, url: &str, content: &super::extract::FetchedPage) {
        let mut cache = self.fetch_cache.lock_or_recover();
        // Pages run to hundreds of KB, so expired ones go rather than wait.
        let now = Instant::now();
        cache.retain(|_, entry| entry.expires_at > now);
        cache.insert(
            url.to_string(),
            CacheEntry {
                value: content.clone(),
                expires_at: Instant::now() + FETCH_CACHE_TTL,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::config::{ENGINE_COOLDOWN, RATE_LIMIT_INTERVAL};
    use super::*;

    #[test]
    fn cache_stores_and_retrieves() {
        let state = ProxyState::new();
        let results = vec![SearchResult {
            title: "Test".to_string(),
            url: "https://example.com".to_string(),
            snippet: "A test result".to_string(),
        }];

        state.cache_search("test query", &results);
        let cached = state.get_cached_search("test query");
        assert!(cached.is_some());
        assert_eq!(cached.unwrap().len(), 1);

        // Miss for different query
        assert!(state.get_cached_search("other query").is_none());
    }

    #[test]
    fn fetch_cache_stores_and_retrieves() {
        let state = ProxyState::new();
        state.cache_fetch(
            "https://example.com",
            &crate::proxy::extract::FetchedPage {
                text: "cached content".to_string(),
                full_length: 14,
                hero_image: None,
                links: Vec::new(),
            },
        );
        let cached = state
            .get_cached_fetch("https://example.com")
            .map(|p| p.text);
        assert!(cached.is_some());
        assert_eq!(cached.unwrap(), "cached content");
    }

    #[test]
    fn engine_failure_tracking() {
        let state = ProxyState::new();
        assert!(state.is_engine_healthy("brave_html", ENGINE_COOLDOWN));
        state.record_failure("brave_html");
        assert!(!state.is_engine_healthy("brave_html", ENGINE_COOLDOWN));
        // Other engines unaffected
        assert!(state.is_engine_healthy("duckduckgo", ENGINE_COOLDOWN));
        assert!(state.is_engine_healthy(AUTO_ENGINES[0], ENGINE_COOLDOWN));
    }

    #[tokio::test]
    async fn per_engine_rate_limit() {
        let state = ProxyState::new();
        // First call should not block
        state
            .rate_limit_engine("brave_html", RATE_LIMIT_INTERVAL)
            .await;
        // Different engine should also not block
        state
            .rate_limit_engine(AUTO_ENGINES[0], RATE_LIMIT_INTERVAL)
            .await;
        // Verify both tracked independently
        let times = state.last_search_time.lock().unwrap();
        assert!(times.contains_key("brave_html"));
        assert!(times.contains_key(AUTO_ENGINES[0]));
    }

    #[test]
    fn rotation_starts_at_the_first_configured_engine() {
        let state = ProxyState::new();
        assert_eq!(state.rotation_order(), AUTO_ENGINES.to_vec());
    }

    /// Asserted against `AUTO_ENGINES` rather than a hard-coded list: engines
    /// come and go as they gain bot walls (Bing, Qwant, Startpage and Mojeek
    /// have all been dropped), and a test that has to be rewritten each time
    /// tests the literal, not the rotation.
    #[test]
    fn rotation_advances_one_engine_at_a_time_and_wraps() {
        let state = ProxyState::new();
        let n = AUTO_ENGINES.len();

        for offset in 0..n {
            let expected: Vec<&str> = (0..n).map(|i| AUTO_ENGINES[(offset + i) % n]).collect();
            assert_eq!(
                state.rotation_order(),
                expected,
                "rotation wrong at offset {}",
                offset
            );
            state.advance_rotation_cursor();
        }

        // A full lap returns to the start.
        assert_eq!(state.rotation_order(), AUTO_ENGINES.to_vec());
    }

    #[test]
    fn rotation_full_cycle_uses_each_engine() {
        let state = ProxyState::new();
        // Track which engine appears first across N consecutive searches.
        // After AUTO_ENGINES.len() advances we should have seen each engine
        // in position 0 exactly once.
        let mut firsts = std::collections::HashSet::new();
        for _ in 0..AUTO_ENGINES.len() {
            firsts.insert(state.rotation_order()[0]);
            state.advance_rotation_cursor();
        }
        assert_eq!(firsts.len(), AUTO_ENGINES.len());
        for engine in AUTO_ENGINES {
            assert!(firsts.contains(*engine));
        }
    }

    #[test]
    fn rotation_includes_all_engines() {
        // Every rotation order returned should be a permutation of all engines.
        let state = ProxyState::new();
        for _ in 0..6 {
            let order = state.rotation_order();
            assert_eq!(order.len(), AUTO_ENGINES.len());
            let mut sorted = order.clone();
            sorted.sort();
            let mut expected: Vec<&str> = AUTO_ENGINES.to_vec();
            expected.sort();
            assert_eq!(sorted, expected);
            state.advance_rotation_cursor();
        }
    }
}
