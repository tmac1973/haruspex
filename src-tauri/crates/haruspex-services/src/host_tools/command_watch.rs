//! Watched background commands with no window: the server's follower. A
//! Code turn that starts a command with `watch` is promised a turn when it
//! ends. In the app the window keeps that promise
//! (`src/lib/shell/backgroundWatch.ts`); here [`BgWatcher`] does. It polls
//! the commands it follows, and when one of a session's ends it waits until
//! the session has no turn running and has core run the notice turn
//! (`CodeTurnService::run_notice_turn`) as the user whose turn started it,
//! with that turn's tools and command reach.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use haruspex_core::agent::CommandReach;
use haruspex_core::code::{CodeTurnService, NoticeEnd};
use haruspex_core::inference::CancellationToken;
use haruspex_core::sync_util::LockExt;
use haruspex_core::HaruspexCore;

use crate::command_run::background::{BgWatch, CodeBgManager};
use crate::host_tools::command::WatchSink;

/// How often the followed commands are looked at.
const POLL: Duration = Duration::from_secs(2);

/// How much of a finished command's log is read, and how much of that the
/// notice shows, as the window reads and shows it.
const LOG_READ_BYTES: u64 = 65536;
const NOTICE_OUTPUT_BYTES: usize = 4096;

/// One background command as the watcher sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcState {
    pub id: String,
    pub running: bool,
    /// None when killed by a signal.
    pub exit_code: Option<i32>,
    pub out_of_memory: bool,
}

/// The background commands, and their logs.
pub trait BgSource: Send + Sync + 'static {
    fn processes(&self) -> Vec<ProcState>;
    /// The end of process `id`'s log; empty when it can't be read.
    fn output(&self, id: &str) -> String;
}

impl BgSource for CodeBgManager {
    fn processes(&self) -> Vec<ProcState> {
        self.status(None)
            .into_iter()
            .map(|p| ProcState {
                id: p.id,
                running: p.running,
                exit_code: p.exit_code,
                out_of_memory: p.out_of_memory,
            })
            .collect()
    }

    fn output(&self, id: &str) -> String {
        self.tail(id, Some(LOG_READ_BYTES)).unwrap_or_default()
    }
}

/// What runs the notice turn.
#[async_trait]
pub trait NoticeTurns: Send + Sync + 'static {
    /// Whether a turn runs in the session now.
    fn busy(&self, session: &str) -> bool;
    /// The turn, opening with `body` and `images` (data URLs).
    async fn run(
        &self,
        user: Option<String>,
        session: String,
        body: (String, Vec<String>),
        policy: (HashSet<String>, CommandReach),
    ) -> NoticeEnd;
}

/// Core's Code turns, as the server runs them for a browser.
pub struct CoreNoticeTurns {
    pub code: Arc<CodeTurnService>,
    pub core: Arc<HaruspexCore>,
    /// Deny commands while Settings → Remote control → Allow remote shell
    /// access is off: on the server, where every turn is a browser's. The
    /// desktop's own turns aren't held to it.
    pub gate_shell: bool,
}

#[async_trait]
impl NoticeTurns for CoreNoticeTurns {
    fn busy(&self, session: &str) -> bool {
        self.code.session_busy(session)
    }

    async fn run(
        &self,
        user: Option<String>,
        session: String,
        body: (String, Vec<String>),
        (mut denied, mut reach): (HashSet<String>, CommandReach),
    ) -> NoticeEnd {
        // As for a browser's Code turn: no commands at all while the remote
        // shell is off, though it was on when the command started.
        if self.gate_shell && !self.core.remote_shell_allowed() {
            denied.extend(haruspex_core::tools::reach::command_tools());
            reach = CommandReach::Denied;
        }
        self.code
            .run_notice_turn(user.as_deref(), &session, body, (denied, reach))
            .await
    }
}

/// How a followed command ended.
#[derive(Clone, Debug)]
struct Ended {
    /// -1 when killed by a signal, as the window reports it.
    exit_code: i32,
    out_of_memory: bool,
    at_ms: u64,
}

struct Followed {
    watch: BgWatch,
    ended: Option<Ended>,
}

struct Inner {
    source: Arc<dyn BgSource>,
    turns: Arc<dyn NoticeTurns>,
    followed: Mutex<Vec<Followed>>,
    /// Sessions whose notice turn is being given now.
    delivering: Mutex<HashSet<String>>,
    stop: CancellationToken,
}

/// Follows watched background commands and gives each session its notice
/// turn when they end. Cheap to clone.
#[derive(Clone)]
pub struct BgWatcher(Arc<Inner>);

impl BgWatcher {
    pub fn new(source: Arc<dyn BgSource>, turns: Arc<dyn NoticeTurns>) -> Self {
        Self(Arc::new(Inner {
            source,
            turns,
            followed: Mutex::new(Vec::new()),
            delivering: Mutex::new(HashSet::new()),
            stop: CancellationToken::new(),
        }))
    }

    /// What `OsCommandHost` hands each watched command to.
    pub fn sink(&self) -> WatchSink {
        let watcher = self.clone();
        Arc::new(move |watch| watcher.follow(watch))
    }

    fn follow(&self, watch: BgWatch) -> bool {
        if self.0.stop.is_cancelled() {
            return false;
        }
        self.0
            .followed
            .lock_or_recover()
            .push(Followed { watch, ended: None });
        true
    }

    /// Look at the followed commands every few seconds until [`Self::stop`].
    pub fn start(&self) {
        let watcher = self.clone();
        tokio::spawn(async move {
            let mut every = tokio::time::interval(POLL);
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = watcher.0.stop.cancelled() => break,
                    _ = every.tick() => {
                        watcher.tick();
                    }
                }
            }
        });
    }

    /// Stop following, before the server stops the commands themselves, so
    /// their ending isn't reported to anyone.
    pub fn stop(&self) {
        self.0.stop.cancel();
        self.0.followed.lock_or_recover().clear();
    }

    /// Note which followed commands have ended, and start the notice turn of
    /// each session that has one waiting and no turn running. Returns the
    /// deliveries it started.
    pub fn tick(&self) -> Vec<tokio::task::JoinHandle<()>> {
        if self.0.stop.is_cancelled() {
            return Vec::new();
        }
        let procs: HashMap<String, ProcState> = self
            .0
            .source
            .processes()
            .into_iter()
            .map(|p| (p.id.clone(), p))
            .collect();
        let now = haruspex_core::time_util::now_ms_u64();
        let mut ready: HashMap<String, Vec<Followed>> = HashMap::new();
        {
            let mut followed = self.0.followed.lock_or_recover();
            // One stopped (`command_stop`, or its session closed) before it
            // ended has nothing to report.
            followed.retain(|f| f.ended.is_some() || procs.contains_key(&f.watch.process_id));
            for f in followed.iter_mut().filter(|f| f.ended.is_none()) {
                let p = &procs[&f.watch.process_id];
                if !p.running {
                    f.ended = Some(Ended {
                        exit_code: p.exit_code.unwrap_or(-1),
                        out_of_memory: p.out_of_memory,
                        at_ms: now,
                    });
                }
            }
            let sessions: HashSet<String> = followed
                .iter()
                .filter(|f| f.ended.is_some())
                .map(|f| f.watch.owner.clone())
                .collect();
            let mut delivering = self.0.delivering.lock_or_recover();
            for session in sessions {
                // A session waits for its turn to end, as the window waits.
                if delivering.contains(&session) || self.0.turns.busy(&session) {
                    continue;
                }
                let (mine, rest): (Vec<Followed>, Vec<Followed>) = followed
                    .drain(..)
                    .partition(|f| f.ended.is_some() && f.watch.owner == session);
                *followed = rest;
                delivering.insert(session.clone());
                ready.insert(session, mine);
            }
        }
        ready
            .into_iter()
            .map(|(session, done)| {
                let watcher = self.clone();
                tokio::spawn(async move { watcher.deliver(session, done).await })
            })
            .collect()
    }

    async fn deliver(&self, session: String, done: Vec<Followed>) {
        let source = self.0.source.clone();
        let finished: Vec<Finished> = done
            .iter()
            .filter_map(|f| {
                let ended = f.ended.as_ref()?;
                Some(Finished {
                    command: f.watch.command.clone(),
                    started_at_ms: f.watch.started_at_ms,
                    finished_at_ms: ended.at_ms,
                    exit_code: ended.exit_code,
                    out_of_memory: ended.out_of_memory,
                    output: source.output(&f.watch.process_id),
                })
            })
            .collect();
        let body = notification(&finished, haruspex_core::time_util::now_ms_u64());
        let first = &done[0].watch;
        let end = self
            .0
            .turns
            .run(
                first.user.clone(),
                session.clone(),
                (body, Vec::new()),
                (first.denied_tools.clone(), first.reach.clone()),
            )
            .await;
        match end {
            NoticeEnd::Saved => {}
            // Not given yet: the next tick tries again.
            NoticeEnd::Busy => {
                if !self.0.stop.is_cancelled() {
                    self.0.followed.lock_or_recover().extend(done);
                }
            }
            NoticeEnd::Gone(why) => {
                log::debug!("[code-bg] no session {session} to tell: {why}");
            }
            NoticeEnd::Failed(why) => {
                log::warn!("[code-bg] the notice turn in {session} did not start: {why}");
            }
        }
        self.0.delivering.lock_or_recover().remove(&session);
    }
}

/// A finished command, for its notice.
#[derive(Clone, Debug)]
pub struct Finished {
    pub command: String,
    pub started_at_ms: u64,
    pub finished_at_ms: u64,
    pub exit_code: i32,
    pub out_of_memory: bool,
    pub output: String,
}

/// The turn's opening message (`buildWatchNotification`). Its first line is
/// how the page knows it for a notice (`isWatchNotification`), so it stays
/// word for word.
pub fn notification(done: &[Finished], now_ms: u64) -> String {
    let mut lines = vec![if done.len() == 1 {
        "A background command you started with watch has finished.".to_string()
    } else {
        format!(
            "{} background commands you started with watch have finished.",
            done.len()
        )
    }];
    for f in done {
        let output = truncate_output(&f.output, NOTICE_OUTPUT_BYTES);
        let mut block = format!(
            "\n$ {}\nexit code: {} · started {}, ran {}, finished {}\n--- output ---\n{}\n---",
            f.command,
            f.exit_code,
            time_of_day(f.started_at_ms),
            format_duration(f.finished_at_ms.saturating_sub(f.started_at_ms)),
            describe_ago(f.finished_at_ms, now_ms),
            if output.is_empty() {
                "(no output)"
            } else {
                &output
            }
        );
        if f.out_of_memory {
            block.push_str("\nKilled: this command went over its memory limit, so the system stopped it. Something it runs allocates without bound: a loop that never ends while it appends, runaway recursion, or loading far more data than intended. It will fail the same way again, so do not re-run it unchanged. Find the cause first, for example by running the failing tests one at a time with a short timeout.");
        }
        lines.push(block);
    }
    lines.push(
        "\nReact as needed: report the result, fix a failure, or run the next step. \
         If nothing is needed, a one-line acknowledgement is fine."
            .to_string(),
    );
    lines.join("\n")
}

fn time_of_day(ms: u64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(ms as i64)
        .single()
        .map(|t| t.format("%H:%M:%S").to_string())
        .unwrap_or_default()
}

/// `formatDuration`: "12s", "3m 4s", "1h 2m".
fn format_duration(ms: u64) -> String {
    let sec = ((ms as f64) / 1000.0).round().max(1.0) as u64;
    if sec < 60 {
        return format!("{sec}s");
    }
    let (m, s) = (sec / 60, sec % 60);
    if m < 60 {
        return if s > 0 {
            format!("{m}m {s}s")
        } else {
            format!("{m}m")
        };
    }
    format!("{}h {}m", m / 60, m % 60)
}

fn describe_ago(at_ms: u64, now_ms: u64) -> String {
    let s = ((now_ms.saturating_sub(at_ms) as f64) / 1000.0).round() as u64;
    match s {
        0..5 => "just now".into(),
        5..60 => format!("{s}s ago"),
        _ => format!("{}m ago", s / 60),
    }
}

/// `truncateCapturedOutput`: the head and tail of `text` within `max`
/// bytes, cut at a line when one is near, with a marker for the middle.
fn truncate_output(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let half = max / 2;
    let mut head_end = half;
    while !text.is_char_boundary(head_end) {
        head_end -= 1;
    }
    let mut tail_start = text.len() - half;
    while !text.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    let mut head = &text[..head_end];
    let mut tail = &text[tail_start..];
    let snap = half / 4;
    if let Some(at) = head.rfind('\n').filter(|at| head.len() - at <= snap) {
        head = &head[..at];
    }
    if let Some(at) = tail.find('\n').filter(|at| *at <= snap) {
        tail = &tail[at + 1..];
    }
    let dropped = text.len() - head.len() - tail.len();
    format!(
        "{head}\n\n[... middle truncated — {} total, {} dropped from the middle. Ask the user to narrow the command (e.g. `| tail -200`, `--since '1 hour ago'`, `| grep <pattern>`) if you need the dropped region ...]\n\n{tail}",
        marker_bytes(text.len()),
        marker_bytes(dropped)
    )
}

fn marker_bytes(n: usize) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KiB", n as f64 / 1024.0)
    } else {
        format!("{:.2} MiB", n as f64 / (1024.0 * 1024.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct FakeSource {
        procs: Mutex<Vec<ProcState>>,
    }

    impl FakeSource {
        fn set(&self, id: &str, running: bool, exit_code: Option<i32>) {
            let mut procs = self.procs.lock().unwrap();
            procs.retain(|p| p.id != id);
            procs.push(ProcState {
                id: id.into(),
                running,
                exit_code,
                out_of_memory: false,
            });
        }

        fn remove(&self, id: &str) {
            self.procs.lock().unwrap().retain(|p| p.id != id);
        }
    }

    impl BgSource for FakeSource {
        fn processes(&self) -> Vec<ProcState> {
            self.procs.lock().unwrap().clone()
        }

        fn output(&self, id: &str) -> String {
            format!("output of {id}")
        }
    }

    /// A turn run: who for, where, and its opening message.
    type Run = (Option<String>, String, String, CommandReach);

    #[derive(Default)]
    struct FakeTurns {
        busy: Mutex<HashSet<String>>,
        /// What the next run answers; Saved once these run out.
        answers: Mutex<Vec<NoticeEnd>>,
        runs: Mutex<Vec<Run>>,
    }

    #[async_trait]
    impl NoticeTurns for FakeTurns {
        fn busy(&self, session: &str) -> bool {
            self.busy.lock().unwrap().contains(session)
        }

        async fn run(
            &self,
            user: Option<String>,
            session: String,
            (body, _): (String, Vec<String>),
            (_, reach): (HashSet<String>, CommandReach),
        ) -> NoticeEnd {
            self.runs.lock().unwrap().push((user, session, body, reach));
            self.answers
                .lock()
                .unwrap()
                .pop()
                .unwrap_or(NoticeEnd::Saved)
        }
    }

    fn watch(user: &str, session: &str, id: &str, command: &str) -> BgWatch {
        BgWatch {
            owner: session.into(),
            process_id: id.into(),
            command: command.into(),
            log_path: String::new(),
            started_at_ms: haruspex_core::time_util::now_ms_u64(),
            user: Some(user.into()),
            denied_tools: HashSet::new(),
            reach: CommandReach::Confined(Arc::new(vec![format!("/work/{user}").into()])),
        }
    }

    fn setup() -> (BgWatcher, Arc<FakeSource>, Arc<FakeTurns>) {
        let source = Arc::new(FakeSource::default());
        let turns = Arc::new(FakeTurns::default());
        (BgWatcher::new(source.clone(), turns.clone()), source, turns)
    }

    async fn tick(w: &BgWatcher) -> usize {
        let started = w.tick();
        let n = started.len();
        for h in started {
            h.await.unwrap();
        }
        n
    }

    /// Each session gets one notice for what ended, as the user whose turn
    /// started the command and held to that turn's folders; a command still
    /// running waits.
    #[tokio::test]
    async fn each_session_is_told_as_its_own_user() {
        let (w, source, turns) = setup();
        let sink = w.sink();
        for (id, running) in [("bg-1", true), ("bg-2", true), ("bg-3", true)] {
            source.set(id, running, None);
        }
        assert!(sink(watch("ann", "s-ann", "bg-1", "cargo build")));
        assert!(sink(watch("ann", "s-ann", "bg-2", "cargo test")));
        assert!(sink(watch("bob", "s-bob", "bg-3", "npm test")));
        assert_eq!(tick(&w).await, 0, "nothing has ended");

        source.set("bg-1", false, Some(0));
        source.set("bg-3", false, Some(1));
        assert_eq!(tick(&w).await, 2);
        let mut runs = turns.runs.lock().unwrap().clone();
        runs.sort_by(|a, b| a.1.cmp(&b.1));
        let (user, session, body, reach) = &runs[0];
        assert_eq!((user.as_deref(), session.as_str()), (Some("ann"), "s-ann"));
        assert!(body.starts_with("A background command you started with watch has finished."));
        assert!(body.contains("$ cargo build\nexit code: 0"));
        assert!(body.contains("output of bg-1"));
        assert!(!body.contains("cargo test"), "still running");
        assert_eq!(
            reach,
            &CommandReach::Confined(Arc::new(vec!["/work/ann".into()]))
        );
        assert_eq!(runs[1].0.as_deref(), Some("bob"));
        assert!(runs[1].2.contains("$ npm test\nexit code: 1"));

        // Told once: the next tick has nothing to say until bg-2 ends.
        assert_eq!(tick(&w).await, 0);
        source.set("bg-2", false, None);
        assert_eq!(tick(&w).await, 1);
        assert!(turns.runs.lock().unwrap()[2]
            .2
            .contains("$ cargo test\nexit code: -1"));
    }

    /// A session with a turn running is told once it ends; a notice turn a
    /// newer turn replaced is given again.
    #[tokio::test]
    async fn a_busy_session_is_told_later() {
        let (w, source, turns) = setup();
        source.set("bg-1", false, Some(0));
        assert!(w.sink()(watch("ann", "s1", "bg-1", "make")));
        turns.busy.lock().unwrap().insert("s1".into());
        assert_eq!(tick(&w).await, 0);
        turns.busy.lock().unwrap().clear();

        turns.answers.lock().unwrap().push(NoticeEnd::Busy);
        assert_eq!(tick(&w).await, 1);
        assert_eq!(tick(&w).await, 1, "tried again");
        assert_eq!(tick(&w).await, 0, "and given");
        assert_eq!(turns.runs.lock().unwrap().len(), 2);
    }

    /// Two commands that end together make one notice.
    #[tokio::test]
    async fn commands_that_end_together_make_one_notice() {
        let (w, source, turns) = setup();
        let sink = w.sink();
        for id in ["bg-1", "bg-2"] {
            source.set(id, false, Some(0));
            assert!(sink(watch("ann", "s1", id, id)));
        }
        assert_eq!(tick(&w).await, 1);
        let body = &turns.runs.lock().unwrap()[0].2;
        assert!(body.starts_with("2 background commands you started with watch have finished."));
        assert!(body.contains("$ bg-1") && body.contains("$ bg-2"));
    }

    /// A command stopped before it ended, and every command once the server
    /// stops, has nothing to report.
    #[tokio::test]
    async fn stopped_commands_and_a_stopped_watcher_tell_nobody() {
        let (w, source, turns) = setup();
        source.set("bg-1", true, None);
        assert!(w.sink()(watch("ann", "s1", "bg-1", "sleep 100")));
        source.remove("bg-1");
        assert_eq!(tick(&w).await, 0);

        source.set("bg-2", true, None);
        assert!(w.sink()(watch("ann", "s1", "bg-2", "sleep 100")));
        w.stop();
        source.set("bg-2", false, Some(0));
        assert_eq!(tick(&w).await, 0);
        assert!(
            !w.sink()(watch("ann", "s1", "bg-3", "true")),
            "not followed"
        );
        assert!(turns.runs.lock().unwrap().is_empty());
    }

    /// The window's wording: the page shows a message that opens this way
    /// as a notice.
    #[test]
    fn the_notice_reads_as_the_windows_does() {
        let f = Finished {
            command: "cargo build".into(),
            started_at_ms: 1_000,
            finished_at_ms: 64_000,
            exit_code: 137,
            out_of_memory: true,
            output: String::new(),
        };
        let body = notification(std::slice::from_ref(&f), 64_000);
        assert!(body.starts_with("A background command you started with watch has finished.\n\n$ cargo build\nexit code: 137 · started "));
        assert!(body.contains(", ran 1m 3s, finished just now\n--- output ---\n(no output)\n---\nKilled: this command went over its memory limit"));
        assert!(body.ends_with("a one-line acknowledgement is fine."));
    }

    #[test]
    fn long_output_keeps_its_head_and_tail() {
        let text = format!("{}\n{}", "a".repeat(5000), "z".repeat(5000));
        let out = truncate_output(&text, 4096);
        assert!(out.starts_with("aaaa") && out.ends_with("zzzz"));
        assert!(out.contains("[... middle truncated — 9.8 KiB total"));
        assert_eq!(truncate_output("short", 4096), "short");
        // A cut never lands inside a character.
        let wide = "é".repeat(3000);
        assert!(truncate_output(&wide, 4095).contains("middle truncated"));
    }

    #[test]
    fn durations_and_ages_read_as_the_windows() {
        assert_eq!(format_duration(400), "1s");
        assert_eq!(format_duration(63_000), "1m 3s");
        assert_eq!(format_duration(120_000), "2m");
        assert_eq!(format_duration(3_720_000), "1h 2m");
        assert_eq!(describe_ago(0, 2_000), "just now");
        assert_eq!(describe_ago(0, 30_000), "30s ago");
        assert_eq!(describe_ago(0, 125_000), "2m ago");
    }
}
