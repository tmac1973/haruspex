//! Auto-fix with no window (#1391, #1717): the server's runner. In the app
//! the window that holds a session takes what Auto-fix holds once the
//! session is idle and runs the turn (`src/lib/stores/code/turnDriver.ts`).
//! Here [`AutoFixer`] does: the watcher's sink tells it when a session's PR
//! holds new events, it waits until the session has no turn running, takes
//! them ([`super::fix::take_fix`]), and has core run the turn as the
//! session's user and save it into the session's thread
//! (`CodeTurnService::run_notice_turn`). A turn that starts meanwhile is
//! steered with the message instead, as the window does.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use haruspex_core::agent::CommandReach;
use haruspex_core::code::NoticeEnd;
use haruspex_core::inference::CancellationToken;
use haruspex_core::scope::UserScopes;
use haruspex_core::sync_util::LockExt;

use super::commands::{api_for, session_place};
use super::fix::{take_fix, FixTake};
use super::watch::{mcp_for, try_again, PrEvent, PrSink, PrWatcher};
use super::PrApiFactory;
use crate::db::{CodeSessionPr, CodeSessionPrPatch, InstanceDb, UserDb};
use crate::host_tools::command_watch::CoreNoticeTurns;

/// How often a session with a turn running is looked at again.
const IDLE_POLL: Duration = Duration::from_secs(2);
/// How many times a message that found the session busy is offered again.
const GIVE_TRIES: usize = 30;
/// Settings → Code → Auto-fix tries, when unset.
const DEFAULT_TRIES: u32 = 3;

/// What runs Auto-fix's turn.
#[async_trait]
pub trait FixTurns: Send + Sync + 'static {
    /// Whether a turn runs in the session now.
    fn busy(&self, session: &str) -> bool;
    /// Hand `body` to the turn running in the session. False when none runs.
    fn steer(&self, session: &str, body: String) -> bool;
    /// Whether the session's last turn is over because someone stopped it.
    fn stopped(&self, session: &str) -> bool;
    /// What `user`'s turn may use and where its commands run.
    fn policy(&self, user: Option<&str>) -> (HashSet<String>, CommandReach);
    async fn run(
        &self,
        user: Option<String>,
        session: String,
        body: String,
        policy: (HashSet<String>, CommandReach),
    ) -> NoticeEnd;
}

#[async_trait]
impl FixTurns for CoreNoticeTurns {
    fn busy(&self, session: &str) -> bool {
        self.code.session_busy(session)
    }

    fn steer(&self, session: &str, body: String) -> bool {
        self.code.steer_turn(session, body)
    }

    fn stopped(&self, session: &str) -> bool {
        self.code.last_turn_stopped(session)
    }

    fn policy(&self, user: Option<&str>) -> (HashSet<String>, CommandReach) {
        haruspex_core::code::unattended_policy(&self.core, user)
    }

    async fn run(
        &self,
        user: Option<String>,
        session: String,
        body: String,
        policy: (HashSet<String>, CommandReach),
    ) -> NoticeEnd {
        // The same gate a watched command's notice turn goes through.
        crate::host_tools::command_watch::NoticeTurns::run(
            self,
            user,
            session,
            (body, Vec::new()),
            policy,
        )
        .await
    }
}

/// Where Auto-fix tells the user something (it gave up): title, body.
pub type FixNotify = Arc<dyn Fn(&str, &str) + Send + Sync>;

struct Inner {
    scopes: UserScopes,
    factory: PrApiFactory,
    turns: Arc<dyn FixTurns>,
    watcher: Arc<PrWatcher>,
    notify: FixNotify,
    /// Sessions Auto-fix is working on now, with whose they are.
    delivering: Mutex<HashSet<(Option<String>, String)>>,
    stop: CancellationToken,
    idle_poll: Duration,
}

/// Runs Auto-fix's turns with no window. Cheap to clone.
#[derive(Clone)]
pub struct AutoFixer(Arc<Inner>);

impl AutoFixer {
    pub fn new(
        scopes: UserScopes,
        factory: PrApiFactory,
        turns: Arc<dyn FixTurns>,
        watcher: Arc<PrWatcher>,
        notify: FixNotify,
    ) -> Self {
        Self(Arc::new(Inner {
            scopes,
            factory,
            turns,
            watcher,
            notify,
            delivering: Mutex::new(HashSet::new()),
            stop: CancellationToken::new(),
            idle_poll: IDLE_POLL,
        }))
    }

    #[cfg(test)]
    fn with_idle_poll(self, idle_poll: Duration) -> Self {
        let inner = Arc::try_unwrap(self.0).ok().expect("not shared yet");
        Self(Arc::new(Inner { idle_poll, ..inner }))
    }

    /// `inner`, for `user`'s sessions, with Auto-fix's turns started when it
    /// holds new events.
    pub fn sink(&self, inner: Arc<dyn PrSink>, user: Option<String>) -> Arc<dyn PrSink> {
        Arc::new(FixingSink {
            inner,
            fixer: self.clone(),
            user,
        })
    }

    /// Start on every session whose PR has events held from before: the
    /// catch-up after a restart.
    pub fn catch_up(&self) -> Vec<tokio::task::JoinHandle<()>> {
        let mut started = Vec::new();
        for scope in self.0.scopes.all() {
            let rows = match scope.db.open_code_session_prs() {
                Ok(rows) => rows,
                Err(e) => {
                    log::warn!("[auto-fix] {e}");
                    continue;
                }
            };
            let user = scope.user_id().map(str::to_string);
            for row in rows.iter().filter(|r| wants_turn(r)) {
                started.extend(self.wake(user.clone(), row.session_id.clone()));
            }
        }
        started
    }

    /// Work on `session`'s held events, unless that already happens.
    pub fn wake(
        &self,
        user: Option<String>,
        session: String,
    ) -> Option<tokio::task::JoinHandle<()>> {
        if self.0.stop.is_cancelled() {
            return None;
        }
        let key = (user, session);
        if !self.0.delivering.lock_or_recover().insert(key.clone()) {
            return None;
        }
        let fixer = self.clone();
        Some(tokio::spawn(async move {
            let ran = fixer.deliver(&key.0, &key.1).await;
            fixer.0.delivering.lock_or_recover().remove(&key);
            // Events held while the turn ran, which the sink's news of
            // found this session busy.
            if ran && fixer.still_held(&key.0, &key.1) {
                fixer.wake(key.0, key.1);
            }
        }))
    }

    /// Start no more turns, before the server stops.
    pub fn stop(&self) {
        self.0.stop.cancel();
    }

    fn still_held(&self, user: &Option<String>, session: &str) -> bool {
        self.0
            .scopes
            .get(user.as_deref())
            .ok()
            .and_then(|s| s.db.code_session_pr(session).ok().flatten())
            .is_some_and(|row| wants_turn(&row))
    }

    /// Wait until the session is idle, take what Auto-fix holds, and run its
    /// turn. Returns whether a turn ran.
    async fn deliver(&self, user: &Option<String>, session: &str) -> bool {
        if !self.idle(session).await {
            return false;
        }
        let Ok(scope) = self.0.scopes.get(user.as_deref()) else {
            return false;
        };
        let row = match scope.db.code_session_pr(session) {
            Ok(Some(row)) if wants_turn(&row) => row,
            _ => return false,
        };
        let place = match session_place(&scope.db, session) {
            Ok((place, _)) => place,
            Err(e) => {
                log::debug!("[auto-fix] {session}: {e}");
                return false;
            }
        };
        let factory = mcp_for(
            &self.0.factory,
            self.0.scopes.instance().clone(),
            user.as_deref(),
            scope.db.clone(),
        );
        let api = api_for(&factory, place, &row.mcp_server_id);
        let tries = max_tries(self.0.scopes.instance(), &scope.db);
        match take_fix(&scope.db, &*api, session, tries).await {
            Err(e) => {
                log::warn!("[auto-fix] {session}: couldn't take its events: {e}");
                false
            }
            Ok((FixTake::Nothing, _)) => false,
            Ok((FixTake::GaveUp { note }, _)) => {
                (self.0.notify)(&pr_title(&row), &note);
                false
            }
            Ok((FixTake::Run { message }, _)) => {
                // The turn likely pushed: look at the PR again now. What is
                // still wrong then is another try, unless someone stopped it.
                if self.give(user, session, message).await {
                    match try_again(&scope.db, session) {
                        Ok(_) => self.0.watcher.nudge(),
                        Err(e) => log::warn!("[auto-fix] {session}: {e}"),
                    }
                } else {
                    poll_soon(&scope.db, &self.0.watcher, session);
                }
                true
            }
        }
    }

    /// Whether the session went idle before [`Self::stop`].
    async fn idle(&self, session: &str) -> bool {
        while self.0.turns.busy(session) {
            tokio::select! {
                _ = self.0.stop.cancelled() => return false,
                _ = tokio::time::sleep(self.0.idle_poll) => {}
            }
        }
        !self.0.stop.is_cancelled()
    }

    /// Run the turn that opens with `message`, or steer the one that runs,
    /// and wait for its end. False when someone stopped it, or the session
    /// is gone: Auto-fix then leaves it at that.
    async fn give(&self, user: &Option<String>, session: &str, message: String) -> bool {
        let turns = &self.0.turns;
        for _ in 0..GIVE_TRIES {
            if turns.busy(session) && turns.steer(session, message.clone()) {
                self.idle(session).await;
                return !turns.stopped(session);
            }
            let policy = turns.policy(user.as_deref());
            match turns
                .run(user.clone(), session.to_string(), message.clone(), policy)
                .await
            {
                NoticeEnd::Saved => return !turns.stopped(session),
                NoticeEnd::Busy => {
                    if self.0.stop.is_cancelled() {
                        return true;
                    }
                    tokio::time::sleep(self.0.idle_poll).await;
                }
                NoticeEnd::Gone(why) => {
                    log::debug!("[auto-fix] no session {session} to fix: {why}");
                    return false;
                }
                NoticeEnd::Failed(why) => {
                    log::warn!("[auto-fix] the turn in {session} did not start: {why}");
                    return true;
                }
            }
        }
        log::warn!("[auto-fix] {session} stayed busy; its message was not given");
        true
    }
}

/// A row Auto-fix has work for: on, may push, and events held.
fn wants_turn(row: &CodeSessionPr) -> bool {
    row.auto_fix && row.can_push && !row.pending.is_empty()
}

/// `#123 Its title`, as the window heads a PR notification.
fn pr_title(row: &CodeSessionPr) -> String {
    let title = row
        .snapshot
        .as_ref()
        .map(|s| s.title.as_str())
        .unwrap_or("");
    format!("#{} {title}", row.number).trim().to_string()
}

/// Settings → Code → Auto-fix tries, as `user` set it.
fn max_tries(instance: &InstanceDb, user: &UserDb) -> u32 {
    haruspex_core::settings::personal::get_section_value_for(
        instance,
        user,
        haruspex_core::settings::SettingsSection::Code,
    )
    .ok()
    .flatten()
    .and_then(|v| v.get("codePrFixTries").and_then(serde_json::Value::as_u64))
    .and_then(|n| u32::try_from(n).ok())
    .unwrap_or(DEFAULT_TRIES)
}

/// Poll the session's PR on the watcher's next pass, and wake it now.
fn poll_soon(db: &UserDb, watcher: &PrWatcher, session: &str) {
    let patch = CodeSessionPrPatch {
        next_poll_at: Some(None),
        ..Default::default()
    };
    if matches!(db.patch_code_session_pr(session, &patch), Ok(Some(_))) {
        watcher.nudge();
    }
}

struct FixingSink {
    inner: Arc<dyn PrSink>,
    fixer: AutoFixer,
    user: Option<String>,
}

impl PrSink for FixingSink {
    fn changed(&self, row: &CodeSessionPr, error: Option<String>) {
        self.inner.changed(row, error);
    }

    fn event(&self, row: &CodeSessionPr, event: &PrEvent) {
        self.inner.event(row, event);
    }

    fn pending(&self, row: &CodeSessionPr) {
        self.inner.pending(row);
        if wants_turn(row) {
            self.fixer.wake(self.user.clone(), row.session_id.clone());
        }
    }
}

#[cfg(test)]
#[path = "fixer_tests.rs"]
mod tests;
