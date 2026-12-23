//! The PR watcher: a background loop that polls every bound, open pull
//! request, saves what it sees, and tells the webviews what changed.
//!
//! It runs in Rust so a webview reload doesn't reset it, and keeps running
//! while the window is hidden to the tray. It stops when the app quits; on
//! the next start every open PR is polled at once, and the diff against what
//! was saved before produces whatever happened meanwhile.
//!
//! What it sees goes to a [`PrSink`]. [`BusPrSink`], which the app and the
//! server both use, publishes it on core's event bus, stamped with the
//! session's user, so the window and a browser follow the same events:
//! - `codePrChanged` `{ session_id, row, error }` after every poll that
//!   reached a row, so a badge redraws even when nothing happened. `error` is
//!   one sentence when GitHub couldn't be read.
//! - `codePrEvent` `{ session_id, event, row }` for each [`PrEvent`].
//!
//! [`PrSink::pending`], while Auto-fix holds events, goes on to the sink
//! inside: the app's tells its window (`code-pr-pending`), which takes
//! it once the session is idle; the server's Auto-fix takes it itself
//! (`fixer.rs`). It is never on the bus, so only one of them runs the turn.

use super::autofix;
use super::commands::session_place;
use super::{
    CheckState, Mergeable, PrApiFactory, PrCheck, PrComment, PrError, PrSnapshot, PrState, PrTarget,
};
use crate::db::{CodeSessionPr, CodeSessionPrPatch, UserDb};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use haruspex_core::scope::{UserScope, UserScopes};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Notify, Semaphore};

/// Polls while checks run, or within half an hour of the last change.
pub const ACTIVE_POLL: Duration = Duration::from_secs(60);
/// Polls once a PR has been quiet for [`QUIET_AFTER`].
pub const QUIET_POLL: Duration = Duration::from_secs(5 * 60);
pub const QUIET_AFTER: Duration = Duration::from_secs(30 * 60);
/// After a failed poll.
pub const RETRY_AFTER: Duration = Duration::from_secs(5 * 60);
/// The loop wakes at least this often, to pick up newly bound PRs.
pub const MAX_SLEEP: Duration = Duration::from_secs(60);
/// A sleep that overran by this much means the computer slept.
pub const SLEPT_AFTER: Duration = Duration::from_secs(2 * 60);
/// PRs polled at once.
pub const PARALLEL: usize = 4;
/// Comment ids remembered per PR.
pub const MAX_SEEN_COMMENTS: usize = 500;

// ── Events ──────────────────────────────────────────────────────────────

pub use crate::db::types::PrEvent;

/// What the watcher has already reported for a PR (the row's `seen`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WatchMemory {
    /// False until the first poll after binding, which records the comments
    /// already there without reporting them.
    pub started: bool,
    pub head_sha: String,
    /// Names of the checks failing on `head_sha`.
    pub failed: Vec<String>,
    pub all_passed: bool,
    pub conflicting: bool,
    /// The last head GitHub said conflicts.
    pub conflict_head: String,
    /// Comment ids seen, newest last.
    pub comment_ids: Vec<String>,
    /// An Auto-fix turn has ended since the last poll: what is still wrong is
    /// another try, though it isn't news.
    pub retry: bool,
}

impl WatchMemory {
    pub fn from_row(row: &CodeSessionPr) -> Self {
        serde_json::from_value(row.seen.clone()).unwrap_or_default()
    }
}

/// What changed between `prev` and `now`, and the memory to keep. `me` is
/// the account the PR was bound with; its own comments are never news.
pub fn diff(prev: &WatchMemory, now: &PrSnapshot, me: &str) -> (Vec<PrEvent>, WatchMemory) {
    let mut events = Vec::new();
    let same_sha = prev.head_sha == now.head_sha;

    let failing: Vec<&PrCheck> = now
        .checks
        .iter()
        .filter(|c| c.state == CheckState::Failure)
        .collect();
    let new_failures: Vec<PrCheck> = failing
        .iter()
        .filter(|c| !(same_sha && prev.failed.contains(&c.name)))
        .map(|c| (*c).clone())
        .collect();
    if !new_failures.is_empty() {
        events.push(PrEvent::ChecksFailed {
            head_sha: now.head_sha.clone(),
            checks: new_failures,
        });
    }

    let all_passed =
        !now.checks.is_empty() && now.checks.iter().all(|c| c.state == CheckState::Success);
    if all_passed && !(same_sha && prev.all_passed) {
        events.push(PrEvent::ChecksPassed {
            head_sha: now.head_sha.clone(),
        });
    }

    // Unknown means GitHub is still working it out: keep what we knew.
    let conflicting = match now.mergeable {
        Mergeable::Conflicting => true,
        Mergeable::Clean => false,
        Mergeable::Unknown => prev.conflicting,
    };
    if conflicting && !prev.conflicting {
        events.push(PrEvent::Conflict {
            head_sha: now.head_sha.clone(),
        });
    }

    let new_comments: Vec<PrComment> = now
        .comments
        .iter()
        .filter(|c| !prev.comment_ids.contains(&c.id))
        .cloned()
        .collect();
    let mut comment_ids = prev.comment_ids.clone();
    comment_ids.extend(new_comments.iter().map(|c| c.id.clone()));
    let overflow = comment_ids.len().saturating_sub(MAX_SEEN_COMMENTS);
    comment_ids.drain(..overflow);
    if prev.started {
        let news: Vec<PrComment> = new_comments
            .into_iter()
            .filter(|c| !c.author.eq_ignore_ascii_case(me))
            .collect();
        if !news.is_empty() {
            events.push(PrEvent::Comments { comments: news });
        }
    }

    match now.state {
        PrState::Merged => events.push(PrEvent::Merged),
        PrState::Closed => events.push(PrEvent::Closed),
        PrState::Open => {}
    }

    let memory = WatchMemory {
        started: true,
        head_sha: now.head_sha.clone(),
        failed: failing.iter().map(|c| c.name.clone()).collect(),
        all_passed,
        conflicting,
        conflict_head: match now.mergeable {
            Mergeable::Conflicting => now.head_sha.clone(),
            _ => prev.conflict_head.clone(),
        },
        comment_ids,
        retry: false,
    };
    (events, memory)
}

/// How long until the next poll of a PR that looks like `snap`, quiet since
/// `quiet_since`.
pub fn next_delay(snap: &PrSnapshot, quiet_since: DateTime<Utc>, now: DateTime<Utc>) -> Duration {
    let running = snap.checks.iter().any(|c| c.state == CheckState::Pending);
    let quiet_for = (now - quiet_since).to_std().unwrap_or_default();
    if running || quiet_for < QUIET_AFTER {
        ACTIVE_POLL
    } else {
        QUIET_POLL
    }
}

// ── Telling the webviews ────────────────────────────────────────────────

/// Where the watcher's news goes: the window's events, the log, or a test's list.
pub trait PrSink: Send + Sync {
    fn changed(&self, row: &CodeSessionPr, error: Option<String>);
    fn event(&self, row: &CodeSessionPr, event: &PrEvent);
    /// Auto-fix holds events for the session: told after each poll until they
    /// are taken, since a take can fail.
    fn pending(&self, row: &CodeSessionPr);
}

/// The sink for one user's sessions, so what it tells says whose they are.
pub type SinkFor = Arc<dyn Fn(&UserScope) -> Arc<dyn PrSink> + Send + Sync>;

/// Publishes a row's changes and events on core's bus, `bus` stamped with
/// the user whose sessions they are, then hands everything to `inner`.
pub struct BusPrSink {
    pub bus: haruspex_core::events::EventBus,
    pub inner: Arc<dyn PrSink>,
}

impl PrSink for BusPrSink {
    fn changed(&self, row: &CodeSessionPr, error: Option<String>) {
        self.bus
            .publish(haruspex_core::events::CoreEvent::CodePrChanged {
                session_id: row.session_id.clone(),
                row: row.clone(),
                error: error.clone(),
            });
        self.inner.changed(row, error);
    }

    fn event(&self, row: &CodeSessionPr, event: &PrEvent) {
        self.bus
            .publish(haruspex_core::events::CoreEvent::CodePrEvent {
                session_id: row.session_id.clone(),
                event: event.clone(),
                row: row.clone(),
            });
        self.inner.event(row, event);
    }

    fn pending(&self, row: &CodeSessionPr) {
        self.inner.pending(row);
    }
}

/// What a session's PR commands need beyond its user's tables: the GitHub
/// clients, the watcher to wake, and each user's sink. The app and the
/// server each build one, and hand the same sinks to [`start`].
#[derive(Clone)]
pub struct PrHost {
    pub scopes: UserScopes,
    pub factory: PrApiFactory,
    pub watcher: Arc<PrWatcher>,
    pub sink: SinkFor,
}

// ── Polling ─────────────────────────────────────────────────────────────

fn rfc3339(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn parse_time(s: Option<&str>) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s?)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

fn later(now: DateTime<Utc>, d: Duration) -> DateTime<Utc> {
    now + ChronoDuration::from_std(d).unwrap_or_default()
}

/// Read one PR, save it, and report. Returns when to poll it next.
pub async fn poll_one(
    db: &UserDb,
    factory: &PrApiFactory,
    sink: &dyn PrSink,
    mut row: CodeSessionPr,
    now: DateTime<Utc>,
) -> DateTime<Utc> {
    let fail = |row: &CodeSessionPr, error: String| {
        let next = later(now, RETRY_AFTER);
        let patch = CodeSessionPrPatch {
            next_poll_at: Some(Some(rfc3339(next))),
            ..Default::default()
        };
        let saved = db
            .patch_code_session_pr(&row.session_id, &patch)
            .ok()
            .flatten();
        sink.changed(saved.as_ref().unwrap_or(row), Some(error));
        next
    };

    let place = match session_place(db, &row.session_id) {
        Ok((place, _)) => place,
        Err(e) => return fail(&row, e),
    };
    let api = factory(PrTarget {
        place,
        mcp_server: row.mcp_server_id.clone(),
    });
    let pr = super::PrRef {
        repo: row.repo.clone(),
        number: row.number,
    };
    let mut result = api.snapshot(row.via, pr.clone()).await;
    if matches!(result, Err(PrError::SignedOut | PrError::Unavailable)) {
        // The backend went away (gh signed out, the server stopped): try the
        // other one, and keep using it if it answers.
        if let Ok(via) = api.via(row.repo.clone()).await {
            if via != row.via {
                result = api.snapshot(via, pr).await;
                if result.is_ok() {
                    row.via = via;
                    if let Err(e) = db.patch_code_session_pr(
                        &row.session_id,
                        &CodeSessionPrPatch {
                            via: Some(via),
                            ..Default::default()
                        },
                    ) {
                        log::warn!(
                            "github pr watch {}: failed to persist backend switch: {e}",
                            row.session_id
                        );
                    }
                }
            }
        }
    }
    let snap = match result {
        Ok(s) => s,
        Err(e) => return fail(&row, e.to_string()),
    };

    let prev = WatchMemory::from_row(&row);
    let (events, mut memory) = diff(&prev, &snap, &row.login);
    let changed = !events.is_empty() || prev.head_sha != snap.head_sha;
    let quiet_since = if changed {
        now
    } else {
        parse_time(row.quiet_since.as_deref()).unwrap_or(now)
    };
    let next = later(now, next_delay(&snap, quiet_since, now));
    let base = CodeSessionPrPatch {
        quiet_since: Some(Some(rfc3339(quiet_since))),
        next_poll_at: Some(Some(rfc3339(next))),
        ..Default::default()
    };
    // Re-read inside the write: Auto-fix may have taken or added events
    // since this poll started.
    let edited = db.edit_code_session_pr(&row.session_id, |cur| {
        let mut patch = CodeSessionPrPatch {
            snapshot: Some(snap.clone()),
            ..base
        };
        auto_fix_after(cur, &events, &prev, &snap, &mut memory, &mut patch);
        patch.seen = Some(serde_json::to_value(&memory).unwrap_or_default());
        (patch, ())
    });
    let saved = match edited {
        Ok(Some((saved, ()))) => saved,
        // Unlinked while we were reading it.
        Ok(None) => return next,
        Err(e) => return fail(&row, e),
    };
    sink.changed(&saved, None);
    for event in &events {
        sink.event(&saved, event);
    }
    if saved.auto_fix && !saved.pending.is_empty() {
        sink.pending(&saved);
    }
    next
}

/// Auto-fix's part of a poll, onto `patch`: hold the new events while it
/// is on, drop held ones that went away, and stop on a merged or closed PR.
/// `prev` is what was seen before this poll, `memory` what is kept of it.
fn auto_fix_after(
    cur: &CodeSessionPr,
    events: &[PrEvent],
    prev: &WatchMemory,
    snap: &PrSnapshot,
    memory: &mut WatchMemory,
    patch: &mut CodeSessionPrPatch,
) {
    if snap.state != PrState::Open {
        if cur.auto_fix || !cur.pending.is_empty() || !cur.tries.is_empty() {
            patch.auto_fix = Some(false);
            patch.pending = Some(Vec::new());
            patch.tries = Some(Default::default());
        }
        return;
    }
    let mut pending = cur.pending.clone();
    let mut tries = cur.tries.clone();
    if cur.auto_fix {
        for e in events {
            autofix::hold(&mut pending, e);
        }
        // Read from `cur`, since the turn may have ended while this poll ran.
        if WatchMemory::from_row(cur).retry {
            for e in autofix::current_problems(snap) {
                autofix::hold(&mut pending, &e);
            }
            // GitHub is still working out whether it conflicts: ask again
            // when it has.
            if snap.mergeable == Mergeable::Unknown {
                memory.conflict_head.clear();
            }
        }
        // A conflict is news once, but one that is still there on a new head
        // is another try, as a check that fails again is.
        if snap.mergeable == Mergeable::Conflicting && prev.conflict_head != snap.head_sha {
            let head_sha = snap.head_sha.clone();
            autofix::hold(&mut pending, &PrEvent::Conflict { head_sha });
        }
    }
    autofix::settle(&mut pending, &mut tries, snap);
    if events
        .iter()
        .any(|e| matches!(e, PrEvent::ChecksPassed { .. }))
    {
        tries.clear();
    }
    if pending != cur.pending {
        patch.pending = Some(pending);
    }
    if tries != cur.tries {
        patch.tries = Some(tries);
    }
}

/// Poll every open PR in `db` (one user's tables) that is due (all of them
/// when `all`), at most [`PARALLEL`] at once. Returns when the loop should
/// next wake.
pub async fn poll_due(
    db: &UserDb,
    factory: &PrApiFactory,
    sink: &Arc<dyn PrSink>,
    now: DateTime<Utc>,
    all: bool,
) -> DateTime<Utc> {
    let wake_by = later(now, MAX_SLEEP);
    let rows = match db.open_code_session_prs() {
        Ok(rows) => rows,
        Err(e) => {
            log::warn!("PR watcher: {e}");
            return wake_by;
        }
    };
    let mut next = wake_by;
    let mut due = Vec::new();
    for row in rows {
        match parse_time(row.next_poll_at.as_deref()) {
            Some(at) if !all && at > now => next = next.min(at),
            _ => due.push(row),
        }
    }
    let gate = Arc::new(Semaphore::new(PARALLEL));
    let mut polls = tokio::task::JoinSet::new();
    for row in due {
        let (db, factory, sink, gate) = (db.clone(), factory.clone(), sink.clone(), gate.clone());
        polls.spawn(async move {
            let _permit = gate.acquire_owned().await;
            poll_one(&db, &factory, &*sink, row, now).await
        });
    }
    while let Some(done) = polls.join_next().await {
        if let Ok(at) = done {
            next = next.min(at);
        }
    }
    next
}

/// Have the watcher poll the session's PR on its next pass, and take what is
/// still wrong then as another try for Auto-fix: one of its turns has ended.
/// The next poll reads it, so that a push the turn made is seen. False when
/// the session has no PR.
pub fn try_again(db: &UserDb, session_id: &str) -> Result<bool, String> {
    let edited = db.edit_code_session_pr(session_id, |cur| {
        let memory = WatchMemory {
            retry: true,
            ..WatchMemory::from_row(cur)
        };
        let patch = CodeSessionPrPatch {
            seen: Some(serde_json::to_value(&memory).unwrap_or_default()),
            next_poll_at: Some(None),
            ..Default::default()
        };
        (patch, ())
    })?;
    Ok(edited.is_some())
}

// ── The loop ────────────────────────────────────────────────────────────

/// Managed state: wakes the loop early, and makes sure it starts once.
#[derive(Default)]
pub struct PrWatcher {
    wake: Notify,
    started: AtomicBool,
}

impl PrWatcher {
    /// Poll what's due now rather than at the next wake.
    pub fn nudge(&self) {
        self.wake.notify_one();
    }
}

/// Start the loop, once: polls with `factory`'s clients and tells each
/// user's `sink`. Call it inside a Tokio runtime: the loop is
/// `tokio::spawn`ed. Every user's sessions are watched: `scopes.all()` each
/// round.
pub fn start(scopes: UserScopes, factory: PrApiFactory, sink: SinkFor, watcher: Arc<PrWatcher>) {
    if watcher.started.swap(true, Ordering::SeqCst) {
        return;
    }
    tokio::spawn(run(scopes, factory, sink, watcher));
}

/// `factory`, for `user_id`'s pull requests (`user` their file): an MCP
/// server they may not use (on a server with users, one an admin didn't
/// share: it is the admin's GitHub account) is left out, so the PR is read
/// with `gh` alone.
pub(crate) fn mcp_for(
    factory: &PrApiFactory,
    instance: Arc<haruspex_core::db::InstanceDb>,
    user_id: Option<&str>,
    user: UserDb,
) -> PrApiFactory {
    let (factory, user_id) = (factory.clone(), user_id.map(str::to_string));
    Arc::new(move |mut target: PrTarget| {
        target.mcp_server = target.mcp_server.filter(|id| {
            haruspex_core::tools::mcp::access::server_usable(
                &instance,
                user_id.as_deref(),
                &user,
                id,
            )
        });
        factory(target)
    })
}

async fn run(scopes: UserScopes, factory: PrApiFactory, sink: SinkFor, watcher: Arc<PrWatcher>) {
    // The first round polls every open PR: the catch-up after a restart.
    let mut all = true;
    loop {
        let now = Utc::now();
        let mut next = later(now, MAX_SLEEP);
        for scope in scopes.all() {
            let sink = sink(&scope);
            let factory = mcp_for(
                &factory,
                scopes.instance().clone(),
                scope.user_id(),
                scope.db.clone(),
            );
            next = next.min(poll_due(&scope.db, &factory, &sink, now, all).await);
        }
        let planned = (next - Utc::now()).to_std().unwrap_or_default();
        let before = Utc::now();
        tokio::select! {
            _ = tokio::time::sleep(planned) => {}
            _ = watcher.wake.notified() => {}
        }
        // Timers don't run while the computer sleeps, so a sleep that ends
        // long after it should have means everything is stale.
        let slept = (Utc::now() - before).to_std().unwrap_or_default();
        all = slept > planned + SLEPT_AFTER;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code::github_pr::{CommentKind, FoundPr, PrAccess, PrApi, PrRef, PrResult, PrVia};
    use crate::server_util::BoxFuture;
    use std::sync::Mutex;

    fn check(name: &str, state: CheckState) -> PrCheck {
        PrCheck {
            name: name.into(),
            state,
            required: false,
            run_id: Some(1),
            job_id: Some(2),
            url: None,
        }
    }

    fn comment(id: &str, author: &str, is_bot: bool) -> PrComment {
        PrComment {
            id: id.into(),
            author: author.into(),
            is_bot,
            body: "Please fix".into(),
            url: id.into(),
            created_at: "2026-11-28T00:00:00Z".into(),
            kind: CommentKind::Conversation,
        }
    }

    fn snap(sha: &str, checks: Vec<PrCheck>) -> PrSnapshot {
        PrSnapshot {
            pr: PrRef {
                repo: "o/n".into(),
                number: 7,
            },
            node_id: "PR_x".into(),
            url: "https://github.com/o/n/pull/7".into(),
            title: "A change".into(),
            state: PrState::Open,
            head_branch: "feature".into(),
            head_sha: sha.into(),
            base_branch: "main".into(),
            mergeable: Mergeable::Clean,
            checks,
            comments: vec![],
            auto_merge_enabled: false,
            is_merge_queue: false,
            merge_queue_base: false,
            author: "me".into(),
            fetched_at: "2026-11-28T00:00:00Z".into(),
        }
    }

    fn kinds(events: &[PrEvent]) -> Vec<&'static str> {
        events
            .iter()
            .map(|e| match e {
                PrEvent::ChecksFailed { .. } => "failed",
                PrEvent::ChecksPassed { .. } => "passed",
                PrEvent::Conflict { .. } => "conflict",
                PrEvent::Comments { .. } => "comments",
                PrEvent::Merged => "merged",
                PrEvent::Closed => "closed",
            })
            .collect()
    }

    // ── diff ────────────────────────────────────────────────────────────

    #[test]
    fn first_poll_keeps_old_comments_quiet() {
        let mut s = snap("a", vec![check("ci", CheckState::Pending)]);
        s.comments = vec![comment("c1", "reviewer", false)];
        let (events, memory) = diff(&WatchMemory::default(), &s, "me");
        assert!(events.is_empty());
        assert!(memory.started);
        assert_eq!(memory.comment_ids, ["c1"]);

        // The next new comment is news.
        s.comments.push(comment("c2", "reviewer", false));
        let (events, _) = diff(&memory, &s, "me");
        let PrEvent::Comments { comments } = &events[0] else {
            panic!("{events:?}")
        };
        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0].id, "c2");
    }

    #[test]
    fn a_failure_already_there_at_bind_is_reported() {
        let s = snap("a", vec![check("ci", CheckState::Failure)]);
        let (events, _) = diff(&WatchMemory::default(), &s, "me");
        assert_eq!(kinds(&events), ["failed"]);
    }

    #[test]
    fn a_failure_is_reported_once_per_head() {
        let failing = snap(
            "a",
            vec![
                check("ci", CheckState::Failure),
                check("lint", CheckState::Success),
            ],
        );
        let (events, memory) = diff(&WatchMemory::default(), &failing, "me");
        let PrEvent::ChecksFailed { head_sha, checks } = &events[0] else {
            panic!("{events:?}")
        };
        assert_eq!(head_sha, "a");
        assert_eq!(
            checks.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
            ["ci"]
        );

        let (again, memory) = diff(&memory, &failing, "me");
        assert!(again.is_empty(), "same failure, same head: no news");

        // A new push that fails the same way is news again.
        let pushed = snap("b", vec![check("ci", CheckState::Failure)]);
        let (events, memory) = diff(&memory, &pushed, "me");
        assert_eq!(kinds(&events), ["failed"]);

        // A second check failing on that head is news; the first isn't.
        let more = snap(
            "b",
            vec![
                check("ci", CheckState::Failure),
                check("e2e", CheckState::Failure),
            ],
        );
        let (events, _) = diff(&memory, &more, "me");
        let PrEvent::ChecksFailed { checks, .. } = &events[0] else {
            panic!("{events:?}")
        };
        assert_eq!(checks.len(), 1);
        assert_eq!(checks[0].name, "e2e");
    }

    #[test]
    fn all_green_is_reported_once() {
        let red = snap("a", vec![check("ci", CheckState::Failure)]);
        let (_, memory) = diff(&WatchMemory::default(), &red, "me");
        let green = snap("b", vec![check("ci", CheckState::Success)]);
        let (events, memory) = diff(&memory, &green, "me");
        assert_eq!(kinds(&events), ["passed"]);
        let (events, _) = diff(&memory, &green, "me");
        assert!(events.is_empty());

        let none = snap("c", vec![]);
        let (events, _) = diff(&memory, &none, "me");
        assert!(events.is_empty(), "no checks is not all passed");
    }

    #[test]
    fn a_conflict_is_reported_once() {
        let mut s = snap("a", vec![]);
        let (_, memory) = diff(&WatchMemory::default(), &s, "me");
        s.mergeable = Mergeable::Conflicting;
        let (events, memory) = diff(&memory, &s, "me");
        assert_eq!(kinds(&events), ["conflict"]);
        // GitHub recomputing (Unknown) is not a new conflict, nor a fix.
        s.mergeable = Mergeable::Unknown;
        let (events, memory) = diff(&memory, &s, "me");
        assert!(events.is_empty());
        assert!(memory.conflicting);
        s.mergeable = Mergeable::Conflicting;
        let (events, memory) = diff(&memory, &s, "me");
        assert!(events.is_empty());
        // Fixed, then conflicting again: news.
        s.mergeable = Mergeable::Clean;
        let (_, memory) = diff(&memory, &s, "me");
        s.mergeable = Mergeable::Conflicting;
        let (events, _) = diff(&memory, &s, "me");
        assert_eq!(kinds(&events), ["conflict"]);
    }

    #[test]
    fn own_comments_are_not_news_but_bots_are() {
        let mut s = snap("a", vec![]);
        let (_, memory) = diff(&WatchMemory::default(), &s, "Me");
        s.comments = vec![
            comment("c1", "me", false),
            comment("c2", "copilot-pull-request-reviewer", true),
        ];
        let (events, memory) = diff(&memory, &s, "Me");
        let PrEvent::Comments { comments } = &events[0] else {
            panic!("{events:?}")
        };
        assert_eq!(comments.len(), 1);
        assert!(comments[0].is_bot);
        assert_eq!(
            memory.comment_ids,
            ["c1", "c2"],
            "own comments are still seen"
        );
    }

    #[test]
    fn merged_and_closed() {
        let (_, memory) = diff(&WatchMemory::default(), &snap("a", vec![]), "me");
        let mut s = snap("a", vec![]);
        s.state = PrState::Merged;
        assert_eq!(kinds(&diff(&memory, &s, "me").0), ["merged"]);
        s.state = PrState::Closed;
        assert_eq!(kinds(&diff(&memory, &s, "me").0), ["closed"]);
    }

    #[test]
    fn remembered_comments_are_capped() {
        let mut s = snap("a", vec![]);
        s.comments = (0..MAX_SEEN_COMMENTS + 10)
            .map(|i| comment(&format!("c{i}"), "x", false))
            .collect();
        let (_, memory) = diff(&WatchMemory::default(), &s, "me");
        assert_eq!(memory.comment_ids.len(), MAX_SEEN_COMMENTS);
        assert_eq!(
            memory.comment_ids.last().unwrap(),
            &format!("c{}", MAX_SEEN_COMMENTS + 9)
        );
    }

    // ── schedule ────────────────────────────────────────────────────────

    #[test]
    fn schedule_bands() {
        let now: DateTime<Utc> = "2026-11-28T12:00:00Z".parse().unwrap();
        let mins = |m: i64| now - ChronoDuration::minutes(m);
        let running = snap("a", vec![check("ci", CheckState::Pending)]);
        let done = snap("a", vec![check("ci", CheckState::Success)]);
        assert_eq!(next_delay(&running, mins(120), now), ACTIVE_POLL);
        assert_eq!(next_delay(&done, mins(5), now), ACTIVE_POLL);
        assert_eq!(next_delay(&done, mins(29), now), ACTIVE_POLL);
        assert_eq!(next_delay(&done, mins(30), now), QUIET_POLL);
        assert_eq!(next_delay(&done, mins(600), now), QUIET_POLL);
    }

    // ── polling ─────────────────────────────────────────────────────────

    /// Snapshots by backend; counts calls.
    struct FakeApi {
        gh: Mutex<PrResult<PrSnapshot>>,
        mcp: PrResult<PrSnapshot>,
        via: PrResult<PrVia>,
        calls: Arc<Mutex<Vec<String>>>,
    }

    impl PrApi for FakeApi {
        fn via(&self, _repo: String) -> BoxFuture<PrResult<PrVia>> {
            self.calls.lock().unwrap().push("via".into());
            let v = self.via.clone();
            Box::pin(async move { v })
        }
        fn access(&self, _: PrVia, _: String, _: Option<String>) -> BoxFuture<PrResult<PrAccess>> {
            unreachable!()
        }
        fn find_for_branch(
            &self,
            _: PrVia,
            _: String,
            _: String,
        ) -> BoxFuture<PrResult<Option<FoundPr>>> {
            unreachable!()
        }
        fn snapshot(&self, via: PrVia, pr: PrRef) -> BoxFuture<PrResult<PrSnapshot>> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("snapshot {via:?} #{}", pr.number));
            let r = match via {
                PrVia::Gh => self.gh.lock().unwrap().clone(),
                PrVia::Mcp => self.mcp.clone(),
            };
            let r = r.map(|mut s| {
                s.pr = pr;
                s
            });
            Box::pin(async move { r })
        }
        fn failed_log(
            &self,
            _: PrVia,
            _: String,
            _: Option<u64>,
            _: u64,
        ) -> BoxFuture<PrResult<String>> {
            unreachable!()
        }
        fn set_auto_merge(&self, _: PrVia, _: PrSnapshot, _: bool) -> BoxFuture<PrResult<()>> {
            unreachable!()
        }
    }

    #[derive(Default)]
    struct Sink {
        changed: Mutex<Vec<(String, Option<String>)>>,
        events: Mutex<Vec<(String, PrEvent)>>,
        pending: Mutex<Vec<String>>,
    }

    impl PrSink for Sink {
        fn changed(&self, row: &CodeSessionPr, error: Option<String>) {
            self.changed
                .lock()
                .unwrap()
                .push((row.session_id.clone(), error));
        }
        fn event(&self, row: &CodeSessionPr, event: &PrEvent) {
            self.events
                .lock()
                .unwrap()
                .push((row.session_id.clone(), event.clone()));
        }
        fn pending(&self, row: &CodeSessionPr) {
            self.pending.lock().unwrap().push(row.session_id.clone());
        }
    }

    fn factory(api: Arc<FakeApi>) -> PrApiFactory {
        Arc::new(move |_| api.clone() as Arc<dyn PrApi>)
    }

    fn fake(gh: PrResult<PrSnapshot>) -> (Arc<FakeApi>, Arc<Mutex<Vec<String>>>) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let api = Arc::new(FakeApi {
            gh: Mutex::new(gh),
            mcp: Ok(snap("m", vec![check("ci", CheckState::Success)])),
            via: Ok(PrVia::Mcp),
            calls: calls.clone(),
        });
        (api, calls)
    }

    /// A session with a bound PR #`number`, last polled with nothing seen.
    fn bound(db: &UserDb, number: u64, next_poll_at: Option<&str>) -> String {
        let id = db
            .create_code_session(std::env::temp_dir().to_str().unwrap(), None, None)
            .unwrap()
            .id;
        let mut s = snap("a", vec![]);
        s.pr.number = number;
        let mut row = CodeSessionPr::new(
            &id,
            s,
            PrVia::Gh,
            None,
            "me".into(),
            true,
            "2026-11-28T00:00:00Z".into(),
        );
        row.next_poll_at = next_poll_at.map(String::from);
        db.put_code_session_pr(&row).unwrap();
        id
    }

    fn at(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    #[tokio::test]
    async fn polls_only_what_is_due_and_saves_it() {
        let db = UserDb::open_in_memory();
        let due = bound(&db, 1, Some("2026-11-28T11:59:00Z"));
        let later_one = bound(&db, 2, Some("2026-11-28T12:03:00Z"));
        let (api, calls) = fake(Ok(snap("a", vec![check("ci", CheckState::Failure)])));
        let sink = Arc::new(Sink::default());
        let sink_dyn: Arc<dyn PrSink> = sink.clone();
        let now = at("2026-11-28T12:00:00Z");

        let next = poll_due(&db, &factory(api), &sink_dyn, now, false).await;
        assert_eq!(*calls.lock().unwrap(), ["snapshot Gh #1"]);
        // The failing check runs on: back in a minute.
        assert_eq!(next, at("2026-11-28T12:01:00Z"));
        let row = db.code_session_pr(&due).unwrap().unwrap();
        assert_eq!(row.next_poll_at.as_deref(), Some("2026-11-28T12:01:00Z"));
        assert_eq!(row.quiet_since.as_deref(), Some("2026-11-28T12:00:00Z"));
        assert!(WatchMemory::from_row(&row).started);
        assert_eq!(*sink.changed.lock().unwrap(), [(due.clone(), None)]);
        let events = sink.events.lock().unwrap();
        assert_eq!(events.len(), 1);
        assert!(matches!(events[0], (ref s, PrEvent::ChecksFailed { .. }) if *s == due));
        drop(events);
        let untouched = db.code_session_pr(&later_one).unwrap().unwrap();
        assert_eq!(
            untouched.next_poll_at.as_deref(),
            Some("2026-11-28T12:03:00Z")
        );
    }

    #[tokio::test]
    async fn catch_up_polls_everything() {
        let db = UserDb::open_in_memory();
        bound(&db, 1, Some("2026-11-28T13:00:00Z"));
        bound(&db, 2, None);
        let (api, calls) = fake(Ok(snap("a", vec![])));
        let sink: Arc<dyn PrSink> = Arc::new(Sink::default());
        poll_due(&db, &factory(api), &sink, at("2026-11-28T12:00:00Z"), true).await;
        let mut c = calls.lock().unwrap().clone();
        c.sort();
        assert_eq!(c, ["snapshot Gh #1", "snapshot Gh #2"]);
    }

    #[tokio::test]
    async fn quiet_prs_back_off() {
        let db = UserDb::open_in_memory();
        let id = bound(&db, 1, None);
        let quiet = CodeSessionPrPatch {
            quiet_since: Some(Some("2026-11-28T11:00:00Z".into())),
            seen: Some(
                serde_json::to_value(WatchMemory {
                    started: true,
                    head_sha: "a".into(),
                    all_passed: true,
                    ..Default::default()
                })
                .unwrap(),
            ),
            ..Default::default()
        };
        db.patch_code_session_pr(&id, &quiet).unwrap();
        let (api, _) = fake(Ok(snap("a", vec![check("ci", CheckState::Success)])));
        let sink = Arc::new(Sink::default());
        let sink_dyn: Arc<dyn PrSink> = sink.clone();
        let next = poll_due(
            &db,
            &factory(api),
            &sink_dyn,
            at("2026-11-28T12:00:00Z"),
            false,
        )
        .await;
        // Nothing new, an hour quiet: the next poll is five minutes out, but
        // the loop still wakes within a minute for new PRs.
        let row = db.code_session_pr(&id).unwrap().unwrap();
        assert_eq!(row.next_poll_at.as_deref(), Some("2026-11-28T12:05:00Z"));
        assert_eq!(row.quiet_since.as_deref(), Some("2026-11-28T11:00:00Z"));
        assert_eq!(next, at("2026-11-28T12:01:00Z"));
        assert!(sink.events.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_signed_out_gh_switches_to_mcp() {
        let db = UserDb::open_in_memory();
        let id = bound(&db, 1, None);
        let (api, calls) = fake(Err(PrError::SignedOut));
        let sink: Arc<dyn PrSink> = Arc::new(Sink::default());
        poll_due(&db, &factory(api), &sink, at("2026-11-28T12:00:00Z"), false).await;
        assert_eq!(
            *calls.lock().unwrap(),
            ["snapshot Gh #1", "via", "snapshot Mcp #1"]
        );
        let row = db.code_session_pr(&id).unwrap().unwrap();
        assert_eq!(row.via, PrVia::Mcp);
        assert_eq!(row.snapshot.unwrap().head_sha, "m");
    }

    #[tokio::test]
    async fn a_failed_poll_reports_and_retries_later() {
        let db = UserDb::open_in_memory();
        let id = bound(&db, 1, None);
        let calls = Arc::new(Mutex::new(Vec::new()));
        let api = Arc::new(FakeApi {
            gh: Mutex::new(Err(PrError::Unavailable)),
            mcp: Err(PrError::Unavailable),
            via: Err(PrError::Unavailable),
            calls,
        });
        let sink = Arc::new(Sink::default());
        let sink_dyn: Arc<dyn PrSink> = sink.clone();
        let next = poll_due(
            &db,
            &factory(api),
            &sink_dyn,
            at("2026-11-28T12:00:00Z"),
            false,
        )
        .await;
        let row = db.code_session_pr(&id).unwrap().unwrap();
        assert_eq!(row.next_poll_at.as_deref(), Some("2026-11-28T12:05:00Z"));
        assert_eq!(row.via, PrVia::Gh, "kept");
        assert_eq!(next, at("2026-11-28T12:01:00Z"));
        let changed = sink.changed.lock().unwrap();
        assert_eq!(changed.len(), 1);
        assert_eq!(
            changed[0].1.as_deref(),
            Some(PrError::Unavailable.to_string().as_str())
        );
    }

    #[tokio::test]
    async fn merged_prs_stop_being_watched() {
        let db = UserDb::open_in_memory();
        let id = bound(&db, 1, None);
        let mut merged = snap("a", vec![]);
        merged.state = PrState::Merged;
        let (api, calls) = fake(Ok(merged));
        let sink = Arc::new(Sink::default());
        let sink_dyn: Arc<dyn PrSink> = sink.clone();
        let f = factory(api);
        let now = at("2026-11-28T12:00:00Z");
        poll_due(&db, &f, &sink_dyn, now, false).await;
        assert!(matches!(sink.events.lock().unwrap()[0].1, PrEvent::Merged));
        poll_due(&db, &f, &sink_dyn, now, true).await;
        assert_eq!(calls.lock().unwrap().len(), 1, "not polled again");
        assert!(db.code_session_pr(&id).unwrap().is_some(), "the row stays");
    }

    fn auto_fix_on(db: &UserDb, id: &str) {
        let patch = CodeSessionPrPatch {
            auto_fix: Some(true),
            ..Default::default()
        };
        db.patch_code_session_pr(id, &patch).unwrap();
    }

    #[tokio::test]
    async fn auto_fix_holds_failures_and_wakes_the_session() {
        let db = UserDb::open_in_memory();
        let id = bound(&db, 1, None);
        auto_fix_on(&db, &id);
        let (api, _) = fake(Ok(snap("a", vec![check("ci", CheckState::Failure)])));
        let sink = Arc::new(Sink::default());
        let sink_dyn: Arc<dyn PrSink> = sink.clone();
        let f = factory(api.clone());
        poll_due(&db, &f, &sink_dyn, at("2026-11-28T12:00:00Z"), true).await;
        let row = db.code_session_pr(&id).unwrap().unwrap();
        assert_eq!(row.pending.len(), 1);
        assert_eq!(*sink.pending.lock().unwrap(), [id.as_str()]);

        // A second failure on the same head joins the held one.
        *api.gh.lock().unwrap() = Ok(snap(
            "a",
            vec![
                check("ci", CheckState::Failure),
                check("e2e", CheckState::Failure),
            ],
        ));
        poll_due(&db, &f, &sink_dyn, at("2026-11-28T12:01:00Z"), true).await;
        let row = db.code_session_pr(&id).unwrap().unwrap();
        let [PrEvent::ChecksFailed { checks, .. }] = row.pending.as_slice() else {
            panic!("{:?}", row.pending)
        };
        assert_eq!(checks.len(), 2);
        assert_eq!(sink.pending.lock().unwrap().len(), 2);
    }

    /// Turns that push but leave the conflict: each new head is a new try,
    /// until Auto-fix gives up. The same head again isn't.
    #[tokio::test]
    async fn a_conflict_that_stays_gets_its_tries_then_auto_fix_gives_up() {
        use crate::code::github_pr::autofix::TakeResult;
        use crate::code::github_pr::commands::take_pending;
        let db = UserDb::open_in_memory();
        let id = bound(&db, 1, None);
        auto_fix_on(&db, &id);
        let (api, _) = fake(Ok(snap("h0", vec![])));
        let sink: Arc<dyn PrSink> = Arc::new(Sink::default());
        let f = factory(api.clone());
        let now = at("2026-11-28T12:00:00Z");
        let mut took = Vec::new();
        for n in 0..4 {
            // GitHub first works out whether the new head merges.
            for mergeable in [
                Mergeable::Unknown,
                Mergeable::Conflicting,
                Mergeable::Conflicting,
            ] {
                let mut s = snap(&format!("h{n}"), vec![]);
                s.mergeable = mergeable;
                *api.gh.lock().unwrap() = Ok(s);
                poll_due(&db, &f, &sink, now, true).await;
            }
            for _ in 0..2 {
                took.push(match take_pending(&db, &*api, &id, 3).await.unwrap().0 {
                    TakeResult::Nothing => "nothing",
                    TakeResult::Run { .. } => "run",
                    TakeResult::GaveUp { .. } => "gave up",
                });
                poll_due(&db, &f, &sink, now, true).await;
            }
        }
        assert_eq!(
            took,
            ["run", "nothing", "run", "nothing", "run", "nothing", "gave up", "nothing"]
        );
        assert!(!db.code_session_pr(&id).unwrap().unwrap().auto_fix);
    }

    /// After a turn that pushed nothing, a conflict is held again: at once, or
    /// when GitHub has worked out that it is still there.
    #[tokio::test]
    async fn a_conflict_on_the_same_push_is_held_again_after_a_turn() {
        let db = UserDb::open_in_memory();
        let id = bound(&db, 1, None);
        auto_fix_on(&db, &id);
        let (api, _) = fake(Ok(snap("a", vec![])));
        let sink: Arc<dyn PrSink> = Arc::new(Sink::default());
        let f = factory(api.clone());
        let mut held = Vec::new();
        for (ended, mergeable) in [
            (false, Mergeable::Conflicting),
            (false, Mergeable::Conflicting),
            (true, Mergeable::Conflicting),
            (true, Mergeable::Unknown),
            (false, Mergeable::Conflicting),
            (false, Mergeable::Conflicting),
            (true, Mergeable::Clean),
        ] {
            if ended {
                assert!(try_again(&db, &id).unwrap());
            }
            let mut s = snap("a", vec![]);
            s.mergeable = mergeable;
            *api.gh.lock().unwrap() = Ok(s);
            poll_due(&db, &f, &sink, at("2026-11-28T12:00:00Z"), true).await;
            let row = db.code_session_pr(&id).unwrap().unwrap();
            held.push(row.pending.len());
            let taken = CodeSessionPrPatch {
                pending: Some(Vec::new()),
                ..Default::default()
            };
            db.patch_code_session_pr(&id, &taken).unwrap();
        }
        assert_eq!(held, [1, 0, 1, 0, 1, 0, 0]);
    }

    #[tokio::test]
    async fn held_events_are_told_again_until_they_are_taken() {
        let db = UserDb::open_in_memory();
        let id = bound(&db, 1, None);
        auto_fix_on(&db, &id);
        let (api, _) = fake(Ok(snap("a", vec![check("ci", CheckState::Failure)])));
        let sink = Arc::new(Sink::default());
        let sink_dyn: Arc<dyn PrSink> = sink.clone();
        let f = factory(api);
        let now = at("2026-11-28T12:00:00Z");
        // The first take failed, so the failure is still held.
        poll_due(&db, &f, &sink_dyn, now, true).await;
        poll_due(&db, &f, &sink_dyn, now, true).await;
        assert_eq!(sink.pending.lock().unwrap().len(), 2);
        let taken = CodeSessionPrPatch {
            pending: Some(Vec::new()),
            ..Default::default()
        };
        db.patch_code_session_pr(&id, &taken).unwrap();
        poll_due(&db, &f, &sink_dyn, now, true).await;
        assert_eq!(sink.pending.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn without_auto_fix_nothing_is_held() {
        let db = UserDb::open_in_memory();
        let id = bound(&db, 1, None);
        let (api, _) = fake(Ok(snap("a", vec![check("ci", CheckState::Failure)])));
        let sink = Arc::new(Sink::default());
        let sink_dyn: Arc<dyn PrSink> = sink.clone();
        poll_due(
            &db,
            &factory(api),
            &sink_dyn,
            at("2026-11-28T12:00:00Z"),
            true,
        )
        .await;
        assert!(db.code_session_pr(&id).unwrap().unwrap().pending.is_empty());
        assert!(sink.pending.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_passing_check_clears_its_tries_and_merging_stops_auto_fix() {
        let db = UserDb::open_in_memory();
        let id = bound(&db, 1, None);
        let patch = CodeSessionPrPatch {
            auto_fix: Some(true),
            tries: Some([("check:ci".to_string(), 2)].into()),
            pending: Some(vec![PrEvent::Conflict {
                head_sha: "a".into(),
            }]),
            ..Default::default()
        };
        db.patch_code_session_pr(&id, &patch).unwrap();
        let mut green = snap("a", vec![check("ci", CheckState::Success)]);
        green.mergeable = Mergeable::Conflicting;
        let (api, _) = fake(Ok(green));
        let sink: Arc<dyn PrSink> = Arc::new(Sink::default());
        let f = factory(api.clone());
        poll_due(&db, &f, &sink, at("2026-11-28T12:00:00Z"), true).await;
        let row = db.code_session_pr(&id).unwrap().unwrap();
        assert!(row.tries.is_empty());
        assert_eq!(row.pending.len(), 1, "still conflicting");
        assert!(row.auto_fix);

        let mut merged = snap("a", vec![]);
        merged.state = PrState::Merged;
        *api.gh.lock().unwrap() = Ok(merged);
        poll_due(&db, &f, &sink, at("2026-11-28T12:01:00Z"), true).await;
        let row = db.code_session_pr(&id).unwrap().unwrap();
        assert!(!row.auto_fix);
        assert!(row.pending.is_empty() && row.tries.is_empty());
    }

    #[tokio::test]
    async fn the_loop_wakes_on_a_nudge() {
        let watcher = PrWatcher::default();
        watcher.nudge();
        // The nudge was stored: the next wait returns at once.
        tokio::time::timeout(Duration::from_millis(100), watcher.wake.notified())
            .await
            .expect("woken");
    }

    /// A user's pull requests are read over only the MCP servers theirs to
    /// use: on a server with users, an admin's unshared GitHub server is
    /// left out for someone who isn't an admin, and they fall back on gh.
    #[test]
    fn a_users_watcher_leaves_out_servers_not_shared_with_them() {
        use crate::code::git::Place;
        let dir = tempfile::tempdir().unwrap();
        let db = Arc::new(haruspex_core::db::InstanceDb::open(&dir.path().join("i.db")).unwrap());
        haruspex_core::settings::put_section_value(
            &db,
            haruspex_core::settings::SettingsSection::Integrations,
            &serde_json::json!({ "integrations": { "mcp": { "servers": [
                { "id": "mine", "enabled": true },
                { "id": "ours", "enabled": true, "shared": true }
            ] } } }),
        )
        .unwrap();
        let ann = db.create_user("ann", "h", true, 0).unwrap().id;
        let bob = db.create_user("bob", "h", false, 0).unwrap().id;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (api, _) = fake(Err(PrError::Unavailable));
        let inner: PrApiFactory = {
            let seen = seen.clone();
            Arc::new(move |t: PrTarget| {
                seen.lock().unwrap().push(t.mcp_server);
                api.clone() as Arc<dyn PrApi>
            })
        };
        let target = |id: &str| PrTarget {
            place: Place::Host,
            mcp_server: Some(id.into()),
        };
        for user in [None, Some(ann.as_str()), Some(bob.as_str())] {
            let file = match user {
                None => db.user(),
                Some(_) => UserDb::open_in_memory(),
            };
            let factory = mcp_for(&inner, db.clone(), user, file);
            factory(target("mine"));
            factory(target("ours"));
        }
        let some = |s: &str| Some(s.to_string());
        assert_eq!(
            *seen.lock().unwrap(),
            [
                some("mine"),
                some("ours"),
                some("mine"),
                some("ours"),
                None,
                some("ours")
            ]
        );
    }

    /// By hand: `HARUSPEX_LIVE_PR=<url> cargo test watch::tests::live -- --ignored
    /// --nocapture`. Binds that PR through the real gh, polls it twice, and
    /// prints the events: the first poll reports what's there, the second
    /// nothing.
    #[tokio::test]
    #[ignore]
    async fn live() {
        use crate::code::git::Place;
        use crate::code::github_pr::{commands, gh::PlaceRunner, parse_pr_url, PrClient};
        let url = std::env::var("HARUSPEX_LIVE_PR").expect("HARUSPEX_LIVE_PR");
        let pr = parse_pr_url(&url).expect("a PR URL");
        let real: PrApiFactory = Arc::new(|t: PrTarget| {
            Arc::new(PrClient::new(Arc::new(PlaceRunner::new(t.place)), None)) as Arc<dyn PrApi>
        });
        let db = UserDb::open_in_memory();
        let id = db
            .create_code_session(std::env::temp_dir().to_str().unwrap(), None, None)
            .unwrap()
            .id;
        let api = real(PrTarget {
            place: Place::Host,
            mcp_server: None,
        });
        commands::link(&db, &*api, &id, &url, None, Some(pr.repo))
            .await
            .unwrap();
        let sink = Arc::new(Sink::default());
        let sink_dyn: Arc<dyn PrSink> = sink.clone();
        for round in 1..=2 {
            let next = poll_due(&db, &real, &sink_dyn, Utc::now(), true).await;
            eprintln!("round {round}: next wake {next}");
            for (_, e) in sink.events.lock().unwrap().drain(..) {
                eprintln!("  {e:?}");
            }
        }
        let row = db.code_session_pr(&id).unwrap().unwrap();
        eprintln!("seen: {}\nnext_poll_at: {:?}", row.seen, row.next_poll_at);
        assert!(sink
            .changed
            .lock()
            .unwrap()
            .iter()
            .all(|(_, e)| e.is_none()));
    }
}
