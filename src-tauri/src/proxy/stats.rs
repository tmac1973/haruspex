//! Search statistics — in-memory session counters, the typed failure
//! kinds, and the `StatSink` trait behind which lifetime persistence
//! hides.
//!
//! The session store (`SearchStats`) is reset at app startup. Lifetime
//! persistence is whatever implements `StatSink` (the SQLite `Database`
//! in production); callers in `proxy/mod.rs` and `search.rs` update both
//! sides per outcome via the `record_*` helpers below. The proxy module
//! deliberately knows nothing about the db layer — the dependency points
//! the other way (db implements this module's trait).

use crate::sync_util::LockExt;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Mutex;

#[allow(unused_imports)]
pub use crate::db::types::{
    DailyEngineStats, DailyGlobal, DailyStatsSnapshot, EngineLifetimeStats, EngineStatDelta,
    EngineStatsCore, LifetimeStatsSnapshot, SearchFailureKind, StatSink,
};

/// Typed engine failure — replaces the bare `String` error that engine
/// functions previously returned, so the rotation layer and stats can
/// classify the reason. Converts cleanly back to `String` at the public
/// Tauri boundary via `Into<String>`.
#[derive(Clone, Debug)]
pub struct SearchFailure {
    pub kind: SearchFailureKind,
    pub message: String,
}

impl SearchFailure {
    pub fn new(kind: SearchFailureKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    /// Convenience for the bulk of message strings we already produce.
    pub fn other(message: impl Into<String>) -> Self {
        Self::new(SearchFailureKind::Other, message)
    }
}

impl std::fmt::Display for SearchFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<SearchFailure> for String {
    fn from(f: SearchFailure) -> String {
        f.message
    }
}

/// Position of this engine in the auto-rotation try order for a given
/// search. Used to bookkeeping first-choice vs. fallback metrics. `None`
/// means this attempt didn't come from auto-rotation (direct provider call).
#[derive(Clone, Copy, Debug)]
pub enum AutoPosition {
    First,
    Fallback,
}

/// One recorded outcome to feed into both session and lifetime stores.
#[derive(Clone, Debug)]
pub struct RecordedOutcome {
    /// Either Ok(latency_ms) on success or Err(kind) on failure.
    pub result: Result<u64, SearchFailureKind>,
    /// How long the attempt took, success or not.
    pub elapsed_ms: u64,
    pub position: Option<AutoPosition>,
}

/// Managed-state wrapper so Tauri commands can inject the sink without
/// naming the concrete implementation.
pub struct StatSinkHandle(pub std::sync::Arc<dyn StatSink>);

/// Which global counter to bump in `record_global_both`.
#[derive(Clone, Copy)]
pub(crate) enum GlobalCounter {
    Query,
    CacheHit,
    AllEnginesFailed,
    /// Browser-assisted search could not run and fell back to the plain
    /// rotation. Counted so a mode that has quietly been degraded for a week
    /// is visible as a number, not only as a banner someone may have missed.
    BrowserFallback,
}

impl GlobalCounter {
    fn db_key(self) -> &'static str {
        match self {
            GlobalCounter::Query => "total_queries",
            GlobalCounter::CacheHit => "cache_hits",
            GlobalCounter::AllEnginesFailed => "all_engines_failed",
            GlobalCounter::BrowserFallback => "browser_fallbacks",
        }
    }
}

/// Update both the in-memory session counters and the lifetime store
/// for a single engine attempt. Persistence failures are logged (by the
/// sink) but don't propagate — a transient DB error shouldn't break the
/// search itself.
pub(super) fn record_outcome_both(
    stats: &SearchStats,
    sink: &dyn StatSink,
    engine: &str,
    outcome: &RecordedOutcome,
) {
    stats.record_outcome(engine, outcome);

    let now = now_ms();
    let (success, latency_ms, failure_column) = match &outcome.result {
        Ok(ms) => (true, *ms, None),
        Err(kind) => (false, 0, Some(kind.db_column())),
    };
    let delta = EngineStatDelta {
        attempt: true,
        success,
        latency_ms,
        failure_latency_ms: if success { 0 } else { outcome.elapsed_ms },
        failure_column,
        now_ms: now,
        first_choice: matches!(outcome.position, Some(AutoPosition::First)),
        fallback: matches!(outcome.position, Some(AutoPosition::Fallback)),
        fallback_success: success && matches!(outcome.position, Some(AutoPosition::Fallback)),
    };
    sink.record_engine(engine, &delta);
}

/// Classify a single engine call's `Result` (success / empty / typed
/// failure) into a `RecordedOutcome` and persist it through both stores.
/// Empty results (Ok with no items) are recorded as a `Empty` failure
/// for stats purposes even though the engine technically succeeded.
pub(crate) fn record_engine_result(
    stats: &SearchStats,
    sink: &dyn StatSink,
    engine: &str,
    result: &Result<Vec<super::SearchResult>, SearchFailure>,
    elapsed_ms: u64,
    position: Option<AutoPosition>,
) {
    let outcome = match result {
        Ok(r) if r.is_empty() => RecordedOutcome {
            result: Err(SearchFailureKind::Empty),
            elapsed_ms,
            position,
        },
        Ok(_) => RecordedOutcome {
            result: Ok(elapsed_ms),
            elapsed_ms,
            position,
        },
        Err(f) => RecordedOutcome {
            result: Err(f.kind),
            elapsed_ms,
            position,
        },
    };
    record_outcome_both(stats, sink, engine, &outcome);
}

pub(crate) fn record_global_both(stats: &SearchStats, sink: &dyn StatSink, counter: GlobalCounter) {
    match counter {
        GlobalCounter::Query => stats.record_query(),
        GlobalCounter::CacheHit => stats.record_cache_hit(),
        GlobalCounter::AllEnginesFailed => stats.record_all_engines_failed(),
        GlobalCounter::BrowserFallback => stats.record_browser_fallback(),
    }
    sink.record_global(counter.db_key());
}

#[derive(Clone, Debug, Default, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct EngineSessionStats {
    #[serde(flatten)]
    #[ts(flatten)]
    pub core: EngineStatsCore,
    #[ts(as = "HashMap<SearchFailureKind, u32>")]
    pub failures_by_kind: HashMap<SearchFailureKind, u64>,
}

#[derive(Clone, Debug, Default, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct GlobalCounters {
    #[ts(type = "number")]
    pub cache_hits: u64,
    #[ts(type = "number")]
    pub total_queries: u64,
    #[ts(type = "number")]
    pub all_engines_failed: u64,
    /// Times browser-assisted search fell back to the plain rotation.
    // `number` like its siblings: without it ts-rs maps u64 to bigint and the
    // one field reads differently from the rest of the struct.
    #[ts(type = "number")]
    pub browser_fallbacks: u64,
}

#[derive(Clone, Debug, Default, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct SessionStatsSnapshot {
    pub engines: Vec<EngineSessionStats>,
    pub globals: GlobalCounters,
}

pub struct SearchStats {
    engines: Mutex<HashMap<String, EngineSessionStats>>,
    globals: Mutex<GlobalCounters>,
}

impl SearchStats {
    pub fn new() -> Self {
        Self {
            engines: Mutex::new(HashMap::new()),
            globals: Mutex::new(GlobalCounters::default()),
        }
    }

    pub fn record_query(&self) {
        let mut g = self.globals.lock_or_recover();
        g.total_queries += 1;
    }

    pub fn record_cache_hit(&self) {
        let mut g = self.globals.lock_or_recover();
        g.cache_hits += 1;
    }

    pub fn record_all_engines_failed(&self) {
        let mut g = self.globals.lock_or_recover();
        g.all_engines_failed += 1;
    }

    pub fn record_browser_fallback(&self) {
        let mut g = self.globals.lock_or_recover();
        g.browser_fallbacks += 1;
    }

    pub fn record_outcome(&self, engine: &str, outcome: &RecordedOutcome) {
        let now = now_ms();
        let mut engines = self.engines.lock_or_recover();
        let entry = engines
            .entry(engine.to_string())
            .or_insert_with(|| EngineSessionStats {
                core: EngineStatsCore {
                    engine: engine.to_string(),
                    ..Default::default()
                },
                ..Default::default()
            });

        let core = &mut entry.core;
        core.attempts += 1;
        match outcome.position {
            Some(AutoPosition::First) => core.first_choice_attempts += 1,
            Some(AutoPosition::Fallback) => core.fallback_attempts += 1,
            None => {}
        }

        match outcome.result {
            Ok(latency_ms) => {
                core.successes += 1;
                core.total_latency_ms += latency_ms;
                if latency_ms > core.max_latency_ms {
                    core.max_latency_ms = latency_ms;
                }
                core.last_success_at = Some(now);
                if matches!(outcome.position, Some(AutoPosition::Fallback)) {
                    core.fallback_successes += 1;
                }
            }
            Err(kind) => {
                *entry.failures_by_kind.entry(kind).or_insert(0) += 1;
                entry.core.total_failure_latency_ms += outcome.elapsed_ms;
                entry.core.last_failure_at = Some(now);
            }
        }
    }

    pub fn snapshot(&self) -> SessionStatsSnapshot {
        let engines = self.engines.lock_or_recover();
        let globals = self.globals.lock_or_recover();
        let mut list: Vec<EngineSessionStats> = engines.values().cloned().collect();
        list.sort_by(|a, b| a.core.engine.cmp(&b.core.engine));
        SessionStatsSnapshot {
            engines: list,
            globals: globals.clone(),
        }
    }
}

impl Default for SearchStats {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) use crate::time_util::now_ms;

#[cfg(test)]
mod tests {
    use super::*;

    fn fail(kind: SearchFailureKind) -> RecordedOutcome {
        RecordedOutcome {
            result: Err(kind),
            elapsed_ms: 0,
            position: None,
        }
    }

    fn success(latency_ms: u64, pos: Option<AutoPosition>) -> RecordedOutcome {
        RecordedOutcome {
            result: Ok(latency_ms),
            elapsed_ms: latency_ms,
            position: pos,
        }
    }

    #[test]
    fn record_outcome_accumulates_per_engine() {
        let s = SearchStats::new();
        s.record_outcome("ddg", &success(100, Some(AutoPosition::First)));
        s.record_outcome("ddg", &success(300, Some(AutoPosition::First)));
        // Failure with explicit First position to verify it's still counted
        // toward first_choice_attempts (rotation tried it first but it lost).
        s.record_outcome(
            "ddg",
            &RecordedOutcome {
                result: Err(SearchFailureKind::RateLimited),
                elapsed_ms: 15_000,
                position: Some(AutoPosition::First),
            },
        );

        let snap = s.snapshot();
        let e = snap
            .engines
            .iter()
            .find(|e| e.core.engine == "ddg")
            .unwrap();
        assert_eq!(e.core.attempts, 3);
        assert_eq!(e.core.successes, 2);
        assert_eq!(e.core.total_latency_ms, 400);
        assert_eq!(e.core.max_latency_ms, 300);
        assert_eq!(e.core.total_failure_latency_ms, 15_000);
        assert_eq!(e.core.first_choice_attempts, 3);
        assert_eq!(e.core.fallback_attempts, 0);
        assert_eq!(
            e.failures_by_kind.get(&SearchFailureKind::RateLimited),
            Some(&1)
        );
        assert!(e.core.last_success_at.is_some());
        assert!(e.core.last_failure_at.is_some());
    }

    #[test]
    fn fallback_success_bookkeeping() {
        let s = SearchStats::new();
        s.record_outcome("brave_html", &fail(SearchFailureKind::Http));
        s.record_outcome("ddg", &success(200, Some(AutoPosition::Fallback)));

        let snap = s.snapshot();
        let ddg = snap
            .engines
            .iter()
            .find(|e| e.core.engine == "ddg")
            .unwrap();
        assert_eq!(ddg.core.fallback_attempts, 1);
        assert_eq!(ddg.core.fallback_successes, 1);
        assert_eq!(ddg.core.first_choice_attempts, 0);
    }

    #[test]
    fn distinct_engines_isolated() {
        let s = SearchStats::new();
        s.record_outcome("ddg", &success(100, None));
        s.record_outcome("mojeek", &fail(SearchFailureKind::Parse));

        let snap = s.snapshot();
        assert_eq!(snap.engines.len(), 2);
        let ddg = snap
            .engines
            .iter()
            .find(|e| e.core.engine == "ddg")
            .unwrap();
        let m = snap
            .engines
            .iter()
            .find(|e| e.core.engine == "mojeek")
            .unwrap();
        assert_eq!(ddg.core.successes, 1);
        assert_eq!(m.core.successes, 0);
        assert_eq!(m.failures_by_kind.get(&SearchFailureKind::Parse), Some(&1));
    }

    #[test]
    fn globals_separate_from_engine_counters() {
        let s = SearchStats::new();
        s.record_query();
        s.record_query();
        s.record_cache_hit();
        s.record_all_engines_failed();

        let snap = s.snapshot();
        assert_eq!(snap.globals.total_queries, 2);
        assert_eq!(snap.globals.cache_hits, 1);
        assert_eq!(snap.globals.all_engines_failed, 1);
        assert_eq!(snap.engines.len(), 0);
    }

    #[test]
    fn failure_kind_db_columns_are_distinct() {
        // Guards against typos that would collapse two kinds onto the
        // same SQL column.
        let cols: Vec<&'static str> = SearchFailureKind::ALL
            .iter()
            .map(|k| k.db_column())
            .collect();
        let unique: std::collections::HashSet<&'static str> = cols.iter().copied().collect();
        assert_eq!(cols.len(), unique.len());
    }

    /// `ALL` is hand-maintained, and everything that sweeps the enum trusts
    /// it. The match is exhaustive, so adding a variant without listing it
    /// here stops compiling rather than quietly shrinking every sweep.
    #[test]
    fn all_variants_are_listed() {
        let mut seen = std::collections::HashSet::new();
        for kind in SearchFailureKind::ALL {
            seen.insert(match kind {
                SearchFailureKind::Http => "http",
                SearchFailureKind::RateLimited => "rate_limited",
                SearchFailureKind::Parse => "parse",
                SearchFailureKind::Empty => "empty",
                SearchFailureKind::Irrelevant => "irrelevant",
                SearchFailureKind::Network => "network",
                SearchFailureKind::Timeout => "timeout",
                SearchFailureKind::Other => "other",
            });
        }
        assert_eq!(seen.len(), SearchFailureKind::ALL.len(), "duplicate in ALL");
    }
}
