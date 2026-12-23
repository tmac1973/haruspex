use super::*;
use crate::code::github_pr::commands::set_auto_fix;
use crate::code::github_pr::commands::tests::{check, failed, linked_in, FakeApi};
use crate::code::github_pr::watch::poll_due;
use crate::code::github_pr::{CheckState, PrApi};
use haruspex_core::events::EventBus;

/// A turn run: who for, where, its opening message, and its reach.
type Run = (Option<String>, String, String, CommandReach);

#[derive(Default)]
struct FakeTurns {
    busy: Mutex<HashSet<String>>,
    /// What the next runs answer, first first; Saved once these run out.
    answers: Mutex<Vec<NoticeEnd>>,
    runs: Mutex<Vec<Run>>,
    steered: Mutex<Vec<(String, String)>>,
    /// The user stops every turn.
    stopped: std::sync::atomic::AtomicBool,
}

impl FakeTurns {
    fn set_busy(&self, session: &str, busy: bool) {
        let mut set = self.busy.lock().unwrap();
        if busy {
            set.insert(session.into());
        } else {
            set.remove(session);
        }
    }
}

#[async_trait]
impl FixTurns for FakeTurns {
    fn busy(&self, session: &str) -> bool {
        self.busy.lock().unwrap().contains(session)
    }

    fn steer(&self, session: &str, body: String) -> bool {
        if !self.busy(session) {
            return false;
        }
        self.steered.lock().unwrap().push((session.into(), body));
        true
    }

    fn stopped(&self, _session: &str) -> bool {
        self.stopped.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn policy(&self, _user: Option<&str>) -> (HashSet<String>, CommandReach) {
        (HashSet::new(), CommandReach::Denied)
    }

    async fn run(
        &self,
        user: Option<String>,
        session: String,
        body: String,
        (_, reach): (HashSet<String>, CommandReach),
    ) -> NoticeEnd {
        self.runs
            .lock()
            .unwrap()
            .push((user, session.clone(), body, reach));
        let mut answers = self.answers.lock().unwrap();
        let end = if answers.is_empty() {
            NoticeEnd::Saved
        } else {
            answers.remove(0)
        };
        // Busy: another turn got there first, and runs now.
        if end == NoticeEnd::Busy {
            self.set_busy(&session, true);
        }
        end
    }
}

type Notes = Arc<Mutex<Vec<(String, String)>>>;

struct Setup {
    fixer: AutoFixer,
    factory: PrApiFactory,
    turns: Arc<FakeTurns>,
    notes: Notes,
    db: UserDb,
    session: String,
}

/// A session whose PR's `ci` fails, with Auto-fix on and the failure held.
async fn setup(api: FakeApi) -> Setup {
    let scopes = UserScopes::new(
        Arc::new(InstanceDb::open_in_memory()),
        EventBus::default(),
        std::env::temp_dir(),
    );
    let db = scopes.local().db;
    let session = linked_in(&db, &api).await;
    set_auto_fix(&db, &session, true).unwrap();
    let patch = CodeSessionPrPatch {
        pending: Some(vec![failed("abc", &["ci"])]),
        ..Default::default()
    };
    db.patch_code_session_pr(&session, &patch).unwrap();
    let api: Arc<dyn PrApi> = Arc::new(api);
    let factory: PrApiFactory = Arc::new(move |_| api.clone());
    let turns = Arc::new(FakeTurns::default());
    let notes: Notes = Arc::default();
    let seen = notes.clone();
    let fixer = AutoFixer::new(
        scopes,
        factory.clone(),
        turns.clone(),
        Arc::new(PrWatcher::default()),
        Arc::new(move |title: &str, body: &str| {
            seen.lock().unwrap().push((title.into(), body.into()))
        }),
    )
    .with_idle_poll(Duration::from_millis(5));
    Setup {
        fixer,
        factory,
        turns,
        notes,
        db,
        session,
    }
}

fn failing_ci() -> FakeApi {
    FakeApi {
        checks: vec![check("ci", CheckState::Failure, Some(2))],
        ..FakeApi::open()
    }
}

struct Quiet;
impl PrSink for Quiet {
    fn changed(&self, _: &CodeSessionPr, _: Option<String>) {}
    fn event(&self, _: &CodeSessionPr, _: &PrEvent) {}
    fn pending(&self, _: &CodeSessionPr) {}
}

/// The watcher's next `n` passes over the PRs that are due, each with the
/// turn it starts. The clock stands still, so a PR is due again only when a
/// turn asked for it.
async fn passes(s: &Setup, n: usize) {
    let sink = s.fixer.sink(Arc::new(Quiet), None);
    for _ in 0..n {
        poll_due(&s.db, &s.factory, &sink, chrono::Utc::now(), false).await;
        while !s.fixer.0.delivering.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
}

async fn wake(s: &Setup) {
    s.fixer
        .wake(None, s.session.clone())
        .expect("started")
        .await
        .unwrap();
}

/// A held failure becomes one turn, opened with the failure and its log,
/// with the user's own policy; it is taken off the row and counted, and the
/// PR is polled again soon.
#[tokio::test]
async fn a_held_failure_gets_a_turn() {
    let s = setup(failing_ci()).await;
    wake(&s).await;
    let runs = s.turns.runs.lock().unwrap().clone();
    assert_eq!(runs.len(), 1);
    let (user, session, body, reach) = &runs[0];
    assert_eq!((user, session), (&None, &s.session));
    assert!(
        body.starts_with("[Auto-fix] PR #7 needs attention:"),
        "{body}"
    );
    assert!(body.contains("- ci"));
    assert!(body.contains("log of job 2"));
    assert_eq!(reach, &CommandReach::Denied);
    let row = s.db.code_session_pr(&s.session).unwrap().unwrap();
    assert!(row.pending.is_empty());
    assert_eq!(row.tries.get("check:ci"), Some(&1));
    assert_eq!(row.next_poll_at, None, "polled again on the next pass");
}

/// Auto-fix waits for the session's own turn to end, as the window does.
#[tokio::test]
async fn it_waits_for_the_running_turn() {
    let s = setup(failing_ci()).await;
    s.turns.set_busy(&s.session, true);
    let handle = s.fixer.wake(None, s.session.clone()).unwrap();
    assert!(
        s.fixer.wake(None, s.session.clone()).is_none(),
        "one at a time per session"
    );
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(s.turns.runs.lock().unwrap().is_empty());
    s.turns.set_busy(&s.session, false);
    handle.await.unwrap();
    assert_eq!(s.turns.runs.lock().unwrap().len(), 1);
}

/// A turn that started between the take and the run is steered with the
/// message, so it isn't lost.
#[tokio::test]
async fn a_turn_that_starts_meanwhile_is_steered() {
    let s = setup(failing_ci()).await;
    s.turns.answers.lock().unwrap().push(NoticeEnd::Busy);
    let handle = s.fixer.wake(None, s.session.clone()).unwrap();
    let turns = &s.turns;
    while turns.steered.lock().unwrap().is_empty() {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    turns.set_busy(&s.session, false);
    handle.await.unwrap();
    let steered = turns.steered.lock().unwrap().clone();
    assert_eq!(steered.len(), 1);
    assert!(steered[0].1.starts_with("[Auto-fix]"));
}

/// After its tries, Auto-fix gives up, says so, and turns itself off; no
/// turn runs.
#[tokio::test]
async fn it_gives_up_and_says_so() {
    let s = setup(failing_ci()).await;
    let patch = CodeSessionPrPatch {
        tries: Some([("check:ci".to_string(), DEFAULT_TRIES)].into()),
        ..Default::default()
    };
    s.db.patch_code_session_pr(&s.session, &patch).unwrap();
    wake(&s).await;
    assert!(s.turns.runs.lock().unwrap().is_empty());
    let notes = s.notes.lock().unwrap().clone();
    assert_eq!(notes.len(), 1);
    assert!(notes[0].0.starts_with("#7"));
    assert_eq!(notes[0].1, "Auto-fix gave up on ci after 3 tries.");
    assert!(!s.db.code_session_pr(&s.session).unwrap().unwrap().auto_fix);
}

/// What no longer fails is dropped, with no turn.
#[tokio::test]
async fn a_fixed_check_needs_no_turn() {
    let s = setup(FakeApi::open()).await;
    wake(&s).await;
    assert!(s.turns.runs.lock().unwrap().is_empty());
    assert!(s
        .db
        .code_session_pr(&s.session)
        .unwrap()
        .unwrap()
        .pending
        .is_empty());
}

/// The watcher's sink starts it for a row Auto-fix has work in; the restart
/// catch-up finds rows held from before; neither runs once stopped.
#[tokio::test]
async fn the_sink_and_the_catch_up_start_it() {
    let s = setup(failing_ci()).await;
    let started = s.fixer.catch_up();
    assert_eq!(started.len(), 1);
    for h in started {
        h.await.unwrap();
    }
    assert_eq!(s.turns.runs.lock().unwrap().len(), 1);

    // Held again; the sink hears of it.
    let patch = CodeSessionPrPatch {
        pending: Some(vec![failed("abc", &["ci"])]),
        ..Default::default()
    };
    let row =
        s.db.patch_code_session_pr(&s.session, &patch)
            .unwrap()
            .unwrap();
    s.fixer.sink(Arc::new(Quiet), None).pending(&row);
    while s.turns.runs.lock().unwrap().len() < 2 {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }

    s.fixer.stop();
    s.db.patch_code_session_pr(&s.session, &patch).unwrap();
    assert!(s.fixer.catch_up().is_empty());
}

/// A turn that pushes nothing leaves the PR as it was: that is a try too, so
/// the failure gets its other turns, and then Auto-fix gives up.
#[tokio::test]
async fn turns_that_push_nothing_are_tries() {
    let s = setup(failing_ci()).await;
    passes(&s, 6).await;
    assert_eq!(s.turns.runs.lock().unwrap().len(), DEFAULT_TRIES as usize);
    let notes = s.notes.lock().unwrap().clone();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].1, "Auto-fix gave up on ci after 3 tries.");
    assert!(!s.db.code_session_pr(&s.session).unwrap().unwrap().auto_fix);
}

/// A turn the user stopped is not started again, whether Auto-fix ran it or
/// handed its message to a turn of theirs. The next push is news as before.
#[tokio::test]
async fn a_stopped_turn_is_not_started_again() {
    let s = setup(failing_ci()).await;
    s.turns
        .stopped
        .store(true, std::sync::atomic::Ordering::SeqCst);
    passes(&s, 4).await;
    assert_eq!(s.turns.runs.lock().unwrap().len(), 1);
    assert!(s.notes.lock().unwrap().is_empty());
    let row = s.db.code_session_pr(&s.session).unwrap().unwrap();
    assert!(row.auto_fix && row.pending.is_empty());
}
