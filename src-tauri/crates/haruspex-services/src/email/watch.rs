//! Research by email: the inbox watcher.
//!
//! One task per Research by email job that picks up requests on arrival. It
//! keeps its own IMAP connection (never the kept session: IDLE ties a
//! session up) with INBOX selected, and waits in IDLE (RFC 2177). When the
//! server reports new mail, it checks the new messages the way a scan does
//! ([`requests::arrivals`]) and, for a request candidate, has the job
//! runner start the job, which decides everything again. A hit is only a
//! hint, and a missed one is caught by the job's schedule.
//!
//! - **IDLE is sent again every [`RENEW`]**: servers drop it after 30
//!   minutes, and home routers often drop a quiet connection sooner. The
//!   DONE that ends it is also the check that the connection still works.
//! - **A server without IDLE is polled** every [`POLL`] on the same
//!   connection.
//! - **Sleep is noticed by the wall clock.** Tokio's timers stop while the
//!   computer sleeps, and a connection that sat in IDLE through a suspend
//!   looks alive. A wait that took far longer on the wall clock than on the
//!   timer means the computer slept, so the task reconnects at once.
//! - **A reconnect looks from where the last connection stopped**, so mail
//!   that came in during the gap is still checked. The first connection
//!   looks for a request candidate still in the Inbox from the last
//!   [`LOOK_BACK_MS`] instead, which catches one that came while the app was
//!   closed: a handled request is moved out of the Inbox.
//! - **Errors back off** from [`BACKOFF_MIN`] to [`BACKOFF_MAX`].
//!
//! The watchers run only while the app (or the server) is running. They
//! report to an [`EmailWatchHost`]: who hears their status and which job
//! runner a hit starts.

use crate::sync_util::LockExt;
use haruspex_core::db::UserDb;
use haruspex_core::jobs::JobRunner;
use haruspex_core::scope::{UserScope, UserScopes};
use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use async_imap::extensions::idle::IdleResponse;
use serde::{Deserialize, Serialize};

use super::auth::{self, EmailAccount};
use super::imap_client::{connect_and_login, within, ImapSession, Timeouts, Wire, TIMEOUTS};
use super::requests;

/// How long one IDLE lasts before it is ended and sent again.
const RENEW: Duration = Duration::from_secs(10 * 60);
/// How often the wall clock is compared with the timer during IDLE.
const CHECK: Duration = Duration::from_secs(30);
/// How often a server without IDLE is asked for new mail.
const POLL: Duration = Duration::from_secs(2 * 60);
/// After new mail, how long the watcher waits for more before it looks, so a
/// burst is checked once.
const SETTLE: Duration = Duration::from_secs(2);
/// A wait this much longer on the wall clock than on the timer means the
/// computer slept.
const SLEPT_SLACK: Duration = Duration::from_secs(60);
/// The first wait before a failed connection is tried again, and the longest.
const BACKOFF_MIN: Duration = Duration::from_secs(2);
const BACKOFF_MAX: Duration = Duration::from_secs(5 * 60);
/// How far back the first look goes, as far as a job's scan does.
const LOOK_BACK_MS: i64 = 48 * 60 * 60 * 1000;
/// A connection this old was healthy, so the next failure waits the least.
const HEALTHY: Duration = Duration::from_secs(60);

/// One job to watch for: its account and trigger phrase.
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct EmailWatchEntry {
    #[ts(type = "number")]
    pub job_id: i64,
    pub account: EmailAccount,
    pub phrase: String,
}

/// The entries to watch, from each Research by email job's saved config and
/// the saved accounts: jobs that pick up on arrival, with a phrase, on an
/// account that is on and may send. One per account, the lowest job id, as a
/// run allows. The same choice as `watchEntries` in `watch.svelte.ts`.
fn entries_from_saved(
    jobs: &[(i64, serde_json::Value)],
    accounts: &[serde_json::Value],
) -> Vec<EmailWatchEntry> {
    let mut jobs: Vec<&(i64, serde_json::Value)> = jobs.iter().collect();
    jobs.sort_by_key(|(id, _)| *id);
    let mut out: Vec<EmailWatchEntry> = Vec::new();
    for (job_id, config) in jobs {
        let text = |key: &str| config.get(key).and_then(|v| v.as_str()).unwrap_or("");
        let phrase = text("phrase").trim();
        if text("pickup") != "arrival" || phrase.is_empty() {
            continue;
        }
        let account = accounts
            .iter()
            .find(|a| a.get("id").and_then(|v| v.as_str()) == Some(text("accountId")))
            .and_then(|a| serde_json::from_value::<EmailAccount>(a.clone()).ok());
        let Some(account) = account.filter(|a| a.enabled && a.send_enabled) else {
            continue;
        };
        if out.iter().any(|e| e.account.id == account.id) {
            continue;
        }
        out.push(EmailWatchEntry {
            job_id: *job_id,
            account,
            phrase: phrase.to_string(),
        });
    }
    out
}

/// What one watcher is doing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum EmailWatchState {
    /// Logging in.
    Connecting,
    /// Waiting in IDLE: new mail is seen within seconds.
    Idle,
    /// The server has no IDLE, so it is asked every two minutes.
    Polling,
    /// The last connection failed; the next try is after a wait.
    Retrying { reason: String },
}

/// One watcher's state, in `email_watch_status` and `email://watch-status`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct EmailWatchStatus {
    #[ts(type = "number")]
    pub job_id: i64,
    pub state: EmailWatchState,
}

/// Doubles from [`BACKOFF_MIN`] up to [`BACKOFF_MAX`].
#[derive(Debug)]
struct Backoff(Duration);

impl Backoff {
    fn new() -> Self {
        Backoff(BACKOFF_MIN)
    }

    /// The wait before the next try; each call doubles the one after.
    fn next(&mut self) -> Duration {
        let wait = self.0;
        self.0 = (self.0 * 2).min(BACKOFF_MAX);
        wait
    }

    fn reset(&mut self) {
        self.0 = BACKOFF_MIN;
    }
}

/// Whether a wait the timer measured as `expected` took so much longer on
/// the wall clock that the computer must have slept. A clock set back is
/// not sleep.
fn slept(before: SystemTime, after: SystemTime, expected: Duration) -> bool {
    after
        .duration_since(before)
        .is_ok_and(|wall| wall > expected + SLEPT_SLACK)
}

/// Where the next look at the Inbox starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cursor {
    validity: u32,
    next: u32,
}

/// What to do after a (re)connect, given the cursor the last connection
/// left and what SELECT reports now.
#[derive(Debug, PartialEq, Eq)]
enum Resume {
    /// The first connection: look for a candidate still in the Inbox.
    Fresh,
    /// The same mailbox: look from where the last connection stopped.
    From(u32),
    /// UIDVALIDITY changed, so the old UIDs mean nothing: look as a first
    /// connection does.
    Reset,
}

fn resume(last: Option<Cursor>, validity: u32) -> Resume {
    match last {
        None => Resume::Fresh,
        Some(c) if c.validity == validity => Resume::From(c.next),
        Some(_) => Resume::Reset,
    }
}

/// Why a connection ended.
enum Stop {
    /// The computer slept: reconnect at once.
    Slept,
    Failed(String),
}

impl From<String> for Stop {
    fn from(e: String) -> Self {
        Stop::Failed(e)
    }
}

/// Which watchers to stop and which to start, to go from `running` to
/// `wanted` (job id → the entry's key). A changed entry is both.
fn plan(running: &HashMap<i64, String>, wanted: &HashMap<i64, String>) -> (Vec<i64>, Vec<i64>) {
    let mut stop: Vec<i64> = running
        .iter()
        .filter(|(id, key)| wanted.get(id) != Some(key))
        .map(|(id, _)| *id)
        .collect();
    let mut start: Vec<i64> = wanted
        .iter()
        .filter(|(id, key)| running.get(id) != Some(key))
        .map(|(id, _)| *id)
        .collect();
    stop.sort_unstable();
    start.sort_unstable();
    (stop, start)
}

/// The watchers the saved Research by email jobs and email accounts of
/// `user` call for. `owner` is their server user, whose passwords they use.
pub fn saved_entries(
    db: &crate::db::InstanceDb,
    user: &UserDb,
    owner: Option<&str>,
) -> Vec<EmailWatchEntry> {
    let jobs: Vec<(i64, serde_json::Value)> = user
        .list_jobs()
        .unwrap_or_default()
        .into_iter()
        .filter(|summary| summary.job_type == "email_research")
        .filter_map(|summary| user.get_job(summary.id).ok())
        .map(|job| {
            let config = job
                .type_config
                .as_deref()
                .and_then(|text| serde_json::from_str(text).ok())
                .unwrap_or(serde_json::Value::Null);
            (job.id, config)
        })
        .collect();
    let accounts = haruspex_core::tools::native::email::configured_email_accounts(db, user, owner);
    entries_from_saved(&jobs, &accounts)
}

/// What decides whether a watcher must restart: everything in its entry.
fn key_of(entry: &EmailWatchEntry) -> String {
    serde_json::to_string(entry).unwrap_or_default()
}

struct Running {
    key: String,
    /// Tells a task that was replaced not to report.
    generation: u64,
    task: tokio::task::JoinHandle<()>,
}

#[derive(Default)]
struct State {
    running: HashMap<i64, Running>,
    states: HashMap<i64, EmailWatchState>,
    generation: u64,
}

/// What the watchers report to: who hears each change of status, and the job
/// runner a request candidate starts, with whose jobs they watch, once there
/// is one.
#[derive(Clone)]
pub struct EmailWatchHost {
    pub status: Arc<dyn Fn(Vec<EmailWatchStatus>) + Send + Sync>,
    #[allow(clippy::type_complexity)]
    pub runner: Arc<dyn Fn() -> Option<(Arc<JobRunner>, UserScope)> + Send + Sync>,
}

/// The running inbox watchers, managed as app state.
#[derive(Clone, Default)]
pub struct EmailWatch {
    state: Arc<Mutex<State>>,
}

impl EmailWatch {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock_or_recover()
    }

    pub fn status(&self) -> Vec<EmailWatchStatus> {
        let s = self.lock();
        let mut out: Vec<EmailWatchStatus> = s
            .states
            .iter()
            .map(|(id, state)| EmailWatchStatus {
                job_id: *id,
                state: state.clone(),
            })
            .collect();
        out.sort_unstable_by_key(|s| s.job_id);
        out
    }

    fn emit(&self, host: &EmailWatchHost) {
        (host.status)(self.status());
    }

    /// Start the watchers the saved jobs and accounts call for. The window
    /// does this whenever either changes (`syncEmailWatch`); a start into the
    /// tray has no window, so it is done once from here.
    pub fn start_from_database(
        &self,
        host: &EmailWatchHost,
        db: &crate::db::InstanceDb,
        user: &UserDb,
        owner: Option<&str>,
    ) {
        let entries = saved_entries(db, user, owner);
        if !entries.is_empty() {
            self.set(host, entries);
        }
    }

    /// Watch what the saved jobs and accounts call for now, stopping the
    /// watchers of jobs that are gone: for a host with no window to sync them.
    pub fn sync_from_database(
        &self,
        host: &EmailWatchHost,
        db: &crate::db::InstanceDb,
        user: &UserDb,
        owner: Option<&str>,
    ) {
        self.set(host, saved_entries(db, user, owner));
    }

    /// Watch exactly these jobs: start new ones, stop gone ones, and restart
    /// any whose account or phrase changed.
    pub fn set(&self, host: &EmailWatchHost, entries: Vec<EmailWatchEntry>) {
        let wanted: HashMap<i64, EmailWatchEntry> =
            entries.into_iter().map(|e| (e.job_id, e)).collect();
        {
            let mut s = self.lock();
            let running: HashMap<i64, String> = s
                .running
                .iter()
                .map(|(id, r)| (*id, r.key.clone()))
                .collect();
            let keys: HashMap<i64, String> =
                wanted.iter().map(|(id, e)| (*id, key_of(e))).collect();
            let (stop, start) = plan(&running, &keys);
            for id in stop {
                if let Some(r) = s.running.remove(&id) {
                    r.task.abort();
                }
                s.states.remove(&id);
            }
            for id in start {
                let entry = wanted[&id].clone();
                s.generation += 1;
                let generation = s.generation;
                let (this, host) = (self.clone(), host.clone());
                let task = tokio::spawn(async move {
                    watch(this, host, generation, entry).await;
                });
                s.running.insert(
                    id,
                    Running {
                        key: keys[&id].clone(),
                        generation,
                        task,
                    },
                );
                s.states.insert(id, EmailWatchState::Connecting);
            }
        }
        self.emit(host);
    }

    /// Stop every watcher, on exit.
    pub fn stop_all(&self) {
        let mut s = self.lock();
        for (_, r) in s.running.drain() {
            r.task.abort();
        }
        s.states.clear();
    }

    /// Record and announce a watcher's state, unless it was replaced.
    fn report(&self, host: &EmailWatchHost, job_id: i64, generation: u64, state: EmailWatchState) {
        {
            let mut s = self.lock();
            if s.running.get(&job_id).map(|r| r.generation) != Some(generation) {
                return;
            }
            if s.states.get(&job_id) == Some(&state) {
                return;
            }
            s.states.insert(job_id, state);
        }
        self.emit(host);
    }

    /// A request candidate arrived, unless the watcher was replaced: the job
    /// starts, with its follow-up runs, whether or not the window is open.
    fn hit(&self, host: &EmailWatchHost, job_id: i64, generation: u64) {
        if self.lock().running.get(&job_id).map(|r| r.generation) != Some(generation) {
            return;
        }
        if let Some((runner, scope)) = (host.runner)() {
            if runner.owns_job(&scope, job_id) {
                runner.request_arrived(&scope, job_id);
            }
        }
    }
}

/// Every user's watchers, each user's apart, since job ids are only unique
/// within one user's file: for a host with no window, which syncs them all.
#[derive(Clone, Default)]
pub struct UserEmailWatches {
    by_user: Arc<Mutex<HashMap<Option<String>, EmailWatch>>>,
}

impl UserEmailWatches {
    /// Watch what every user's saved jobs and the saved accounts call for,
    /// and stop the watchers of users who are gone. `host` is the host for
    /// one user's watchers.
    pub fn sync_all(
        &self,
        scopes: &UserScopes,
        db: &crate::db::InstanceDb,
        host: impl Fn(&UserScope) -> EmailWatchHost,
    ) {
        let scopes = scopes.all();
        let watches: Vec<(EmailWatch, UserScope)> = {
            let mut by_user = self.by_user.lock_or_recover();
            by_user.retain(|user, watch| {
                let kept = scopes.iter().any(|s| s.user_id() == user.as_deref());
                if !kept {
                    watch.stop_all();
                }
                kept
            });
            scopes
                .into_iter()
                .map(|scope| {
                    let user = scope.user_id().map(str::to_string);
                    (by_user.entry(user).or_default().clone(), scope)
                })
                .collect()
        };
        for (watch, scope) in watches {
            watch.sync_from_database(&host(&scope), db, &scope.db, scope.user_id());
        }
    }

    /// Stop `user`'s watchers, when they are removed, without waiting for the
    /// next [`Self::sync_all`].
    pub fn stop_user(&self, user: &str) {
        if let Some(watch) = self
            .by_user
            .lock_or_recover()
            .remove(&Some(user.to_string()))
        {
            watch.stop_all();
        }
    }

    /// Stop every user's watchers, on exit.
    pub fn stop_all(&self) {
        for (_, watch) in self.by_user.lock_or_recover().drain() {
            watch.stop_all();
        }
    }
}

/// One watcher's task: connect, watch, and on failure wait and connect
/// again, for as long as it is not aborted.
async fn watch(
    registry: EmailWatch,
    host: EmailWatchHost,
    generation: u64,
    entry: EmailWatchEntry,
) {
    let job_id = entry.job_id;
    let ctx = Ctx {
        registry: &registry,
        host: &host,
        generation,
        entry: &entry,
    };
    let mut backoff = Backoff::new();
    let mut cursor: Option<Cursor> = None;
    loop {
        let began = Instant::now();
        let stop = match connection(&ctx, &mut cursor).await {
            Ok(never) => match never {},
            Err(stop) => stop,
        };
        if began.elapsed() >= HEALTHY {
            backoff.reset();
        }
        match stop {
            Stop::Slept => {
                log::info!("email watch for job {job_id}: the computer slept, reconnecting");
                registry.report(&host, job_id, generation, EmailWatchState::Connecting);
            }
            Stop::Failed(reason) => {
                let wait = backoff.next();
                log::warn!(
                    "email watch for job {job_id} failed, trying again in {} s: {reason}",
                    wait.as_secs()
                );
                registry.report(
                    &host,
                    job_id,
                    generation,
                    EmailWatchState::Retrying { reason },
                );
                tokio::time::sleep(wait).await;
            }
        }
    }
}

struct Ctx<'a> {
    registry: &'a EmailWatch,
    host: &'a EmailWatchHost,
    generation: u64,
    entry: &'a EmailWatchEntry,
}

impl Ctx<'_> {
    fn report(&self, state: EmailWatchState) {
        self.registry
            .report(self.host, self.entry.job_id, self.generation, state);
    }

    fn hit(&self) {
        self.registry
            .hit(self.host, self.entry.job_id, self.generation);
    }
}

/// One connection, from login until it fails or the computer sleeps.
async fn connection(ctx: &Ctx<'_>, cursor: &mut Option<Cursor>) -> Result<Infallible, Stop> {
    let t = TIMEOUTS;
    let account = auth::resolve(&ctx.entry.account).await?;
    let host = account.imap_host.clone();
    let mut session = connect_and_login(&account, &t).await?;
    let caps = within(t.command, &host, "CAPABILITY", session.capabilities()).await?;
    let has_idle = caps.has_str("IDLE");
    let mailbox = within(t.command, &host, "SELECT INBOX", session.select("INBOX")).await?;
    let validity = mailbox.uid_validity.unwrap_or(0);
    let now_next = mailbox.uid_next.unwrap_or(1);
    let here = Cursor {
        validity,
        next: now_next,
    };
    let c = catch_up(ctx, &mut session, &account, cursor, here, &t).await?;
    if has_idle {
        ctx.report(EmailWatchState::Idle);
        idle_loop(ctx, session, &account, c, &t).await
    } else {
        ctx.report(EmailWatchState::Polling);
        poll_loop(ctx, session, &account, c, &t).await
    }
}

/// The look a new connection starts with. `here` is where the Inbox stands
/// now. A first look that fails leaves `cursor` as it was, so the next
/// connection makes it again.
async fn catch_up<'c, S: Wire>(
    ctx: &Ctx<'_>,
    session: &mut async_imap::Session<S>,
    account: &EmailAccount,
    cursor: &'c mut Option<Cursor>,
    here: Cursor,
    t: &Timeouts,
) -> Result<&'c mut Cursor, String> {
    match resume(*cursor, here.validity) {
        Resume::Fresh | Resume::Reset => {
            let since_ms = crate::time_util::now_ms() - LOOK_BACK_MS;
            if requests::any_candidate(session, account, &ctx.entry.phrase, since_ms, t).await? {
                ctx.hit();
            }
            Ok(cursor.insert(here))
        }
        Resume::From(next) => {
            let c = cursor.insert(Cursor { next, ..here });
            look(ctx, session, account, c, t).await?;
            Ok(c)
        }
    }
}

/// Check the new messages and announce a request candidate.
async fn look<S: Wire>(
    ctx: &Ctx<'_>,
    session: &mut async_imap::Session<S>,
    account: &EmailAccount,
    cursor: &mut Cursor,
    t: &Timeouts,
) -> Result<(), String> {
    let found = requests::arrivals(session, account, &ctx.entry.phrase, cursor.next, t).await?;
    cursor.next = found.next;
    if found.request {
        ctx.hit();
    }
    Ok(())
}

async fn idle_loop(
    ctx: &Ctx<'_>,
    mut session: ImapSession,
    account: &EmailAccount,
    cursor: &mut Cursor,
    t: &Timeouts,
) -> Result<Infallible, Stop> {
    let host = account.imap_host.as_str();
    let failed = |e: async_imap::error::Error| format!("IDLE on {host} failed: {e}");
    loop {
        let mut handle = session.idle();
        within(t.command, host, "IDLE", handle.init()).await?;
        let began = Instant::now();
        let mut wall = SystemTime::now();
        let mail = loop {
            let (wait, _interrupt) = handle.wait_with_timeout(CHECK);
            match wait.await.map_err(failed)? {
                IdleResponse::NewData(_) => break true,
                IdleResponse::ManualInterrupt => break false,
                IdleResponse::Timeout => {
                    let now = SystemTime::now();
                    if slept(wall, now, CHECK) {
                        return Err(Stop::Slept);
                    }
                    wall = now;
                    if began.elapsed() >= RENEW {
                        break false;
                    }
                }
            }
        };
        if mail {
            // More mail often follows (a burst, or the EXPUNGE of a move);
            // look once it has gone quiet.
            loop {
                let (wait, _interrupt) = handle.wait_with_timeout(SETTLE);
                match wait.await.map_err(failed)? {
                    IdleResponse::NewData(_) => continue,
                    _ => break,
                }
            }
        }
        session = within(t.command, host, "DONE", handle.done()).await?;
        if mail {
            look(ctx, &mut session, account, cursor, t).await?;
        }
    }
}

async fn poll_loop(
    ctx: &Ctx<'_>,
    mut session: ImapSession,
    account: &EmailAccount,
    cursor: &mut Cursor,
    t: &Timeouts,
) -> Result<Infallible, Stop> {
    loop {
        let wall = SystemTime::now();
        tokio::time::sleep(POLL).await;
        if slept(wall, SystemTime::now(), POLL) {
            return Err(Stop::Slept);
        }
        look(ctx, &mut session, account, cursor, t).await?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_jobs_are_watched_one_per_account_when_they_pick_up_on_arrival() {
        use serde_json::json;
        let account = |id: &str, enabled: bool, send: bool| {
            json!({
                "id": id, "label": id, "enabled": enabled, "sendEnabled": send,
                "provider": "custom", "emailAddress": format!("{id}@example.com"),
                "password": "", "passwordRef": format!("email:{id}"),
                "imapHost": "imap.example.com", "imapPort": 993, "imapTls": "implicit",
                "smtpHost": "smtp.example.com", "smtpPort": 465, "smtpTls": "implicit"
            })
        };
        let job = |account: &str, phrase: &str, pickup: &str| json!({ "accountId": account, "phrase": phrase, "pickup": pickup });
        let accounts = [
            account("work", true, true),
            account("off", false, true),
            account("readonly", true, false),
        ];
        let jobs = [
            (7, job("work", " [ask] ", "arrival")),
            // An older job on the same account wins.
            (3, job("work", "[first]", "arrival")),
            (4, job("work", "[sched]", "schedule")),
            (5, job("off", "[ask]", "arrival")),
            (6, job("readonly", "[ask]", "arrival")),
            (8, job("gone", "[ask]", "arrival")),
            (9, job("work", "  ", "arrival")),
        ];
        let entries = entries_from_saved(&jobs, &accounts);
        let watched: Vec<(i64, &str, &str)> = entries
            .iter()
            .map(|e| (e.job_id, e.account.id.as_str(), e.phrase.as_str()))
            .collect();
        assert_eq!(watched, [(3, "work", "[first]")]);
    }

    #[test]
    fn backoff_doubles_to_its_limit_and_resets() {
        let mut b = Backoff::new();
        let waits: Vec<u64> = (0..10).map(|_| b.next().as_secs()).collect();
        assert_eq!(waits, vec![2, 4, 8, 16, 32, 64, 128, 256, 300, 300]);
        b.reset();
        assert_eq!(b.next(), BACKOFF_MIN);
    }

    #[test]
    fn a_wait_much_longer_on_the_wall_clock_means_the_computer_slept() {
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        assert!(!slept(t0, t0 + Duration::from_secs(31), CHECK));
        assert!(!slept(t0, t0 + Duration::from_secs(89), CHECK));
        assert!(slept(t0, t0 + Duration::from_secs(3600), CHECK));
        // A clock set back is not sleep.
        assert!(!slept(t0, t0 - Duration::from_secs(3600), CHECK));
    }

    #[test]
    fn a_reconnect_looks_from_where_the_last_connection_stopped() {
        assert_eq!(resume(None, 7), Resume::Fresh);
        let c = Cursor {
            validity: 7,
            next: 120,
        };
        assert_eq!(resume(Some(c), 7), Resume::From(120));
        assert_eq!(resume(Some(c), 8), Resume::Reset);
    }

    #[tokio::test]
    async fn a_first_look_that_fails_is_made_again() {
        use crate::email::imap_client::tests::scripted;
        let entry = EmailWatchEntry {
            job_id: 1,
            account: serde_json::from_value(serde_json::json!({
                "id": "a", "label": "A", "enabled": true, "sendEnabled": true,
                "provider": "custom", "emailAddress": "me@example.com", "password": "",
                "imapHost": "imap.example.com", "imapPort": 993, "imapTls": "implicit",
                "smtpHost": "smtp.example.com", "smtpPort": 465, "smtpTls": "implicit"
            }))
            .unwrap(),
            phrase: "[ask]".into(),
        };
        let host = EmailWatchHost {
            status: Arc::new(|_| {}),
            runner: Arc::new(|| None),
        };
        let ctx = Ctx {
            registry: &EmailWatch::default(),
            host: &host,
            generation: 0,
            entry: &entry,
        };
        let here = Cursor {
            validity: 7,
            next: 120,
        };
        let mut cursor = None;

        let (mut session, _) =
            scripted(|_| Some("TAG NO [UNAVAILABLE] try later\r\n".into())).await;
        let failed = catch_up(
            &ctx,
            &mut session,
            &entry.account,
            &mut cursor,
            here,
            &TIMEOUTS,
        )
        .await;
        assert!(failed.is_err());
        assert_eq!(resume(cursor, 7), Resume::Fresh);

        let (mut session, _) = scripted(|_| Some("* SEARCH\r\nTAG OK done\r\n".into())).await;
        catch_up(
            &ctx,
            &mut session,
            &entry.account,
            &mut cursor,
            here,
            &TIMEOUTS,
        )
        .await
        .unwrap();
        assert_eq!(cursor, Some(here));
    }

    #[test]
    fn set_restarts_only_what_changed() {
        let map = |pairs: &[(i64, &str)]| -> HashMap<i64, String> {
            pairs.iter().map(|(id, k)| (*id, k.to_string())).collect()
        };
        let running = map(&[(1, "a"), (2, "b"), (3, "c")]);
        let wanted = map(&[(1, "a"), (2, "b2"), (4, "d")]);
        let (stop, start) = plan(&running, &wanted);
        assert_eq!(stop, vec![2, 3]);
        assert_eq!(start, vec![2, 4]);
        assert_eq!(plan(&running, &running), (vec![], vec![]));
    }

    #[test]
    fn the_status_serialises_with_a_state_tag() {
        let s = EmailWatchStatus {
            job_id: 5,
            state: EmailWatchState::Retrying {
                reason: "no route".into(),
            },
        };
        assert_eq!(
            serde_json::to_value(&s).unwrap(),
            serde_json::json!({ "jobId": 5, "state": { "state": "retrying", "reason": "no route" } })
        );
    }
}
