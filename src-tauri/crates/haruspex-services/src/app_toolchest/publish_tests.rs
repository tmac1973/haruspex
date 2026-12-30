//! What the session header shows of an app, and publishing from it, against
//! the mock App Toolchest.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering;
use std::time::Duration;

use haruspex_core::db::types::CodeLocation;
use haruspex_core::events::CoreEvent;

use super::deploy_tests::Bench;
use super::provision::DeployOutcome;
use super::publish::{self, DeployProblem, DeployPublishArgs, DeployPublished, DeployState};
use super::targets;

struct Site {
    b: Bench,
    session: String,
    root: PathBuf,
}

impl Site {
    async fn new(app: &str) -> Self {
        let b = Bench::new().await;
        let made = b.make(app, app).await;
        assert_eq!(made.outcome, DeployOutcome::Done, "{:?}", made.error);
        let root = PathBuf::from(made.root.unwrap());
        let at = CodeLocation {
            wsl_distro: None,
            root: root.to_string_lossy().into_owned(),
        };
        let db = b.d.scopes.local().db;
        let session = db.create_code_session_in(&at, None, None, None).unwrap().id;
        Self { b, session, root }
    }

    async fn state(&self) -> DeployState {
        let state = publish::state(&self.b.d, &self.session).await.unwrap();
        state.unwrap()
    }

    fn args(&self, commit: &str) -> DeployPublishArgs {
        DeployPublishArgs {
            id: format!("p-{}", self.session),
            session_id: self.session.clone(),
            commit: commit.into(),
        }
    }

    async fn publish(&self, commit: &str) -> DeployPublished {
        publish::publish(&self.b.d, self.args(commit))
            .await
            .unwrap()
    }

    fn commit(&self, name: &str) {
        std::fs::write(self.root.join(name), name).unwrap();
        git(&self.root, &["add", "."]);
        git(&self.root, &["commit", "-qm", &format!("add {name}")]);
    }
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_shows_the_commits_and_the_work_not_in_them() {
    let s = Site::new("notes").await;
    let head = s.b.apps.head("notes").unwrap();
    let state = s.state().await;
    assert_eq!(state.problem, None, "{:?}", state.detail);
    assert_eq!(state.sync.as_deref(), Some("synced"));
    let preview = state.preview.unwrap();
    assert_eq!(
        (preview.id, preview.subject),
        (head, Some("starter".into()))
    );
    assert_eq!(state.live, None);
    assert_eq!((state.unpushed, state.uncommitted), (Some(0), 0));
    let page =
        s.b.apps
            .git_url("notes")
            .replace("/git/notes.git", "/apps/notes");
    assert_eq!(state.app_page, Some(page));
    let live = state.target.live_url.as_deref();
    assert_eq!(live, Some("http://notes.localhost"));

    s.commit("one.txt");
    std::fs::write(s.root.join("two.txt"), "2").unwrap();
    let state = s.state().await;
    assert_eq!((state.unpushed, state.uncommitted), (Some(1), 1));

    // A commit the project hasn't got: nothing is made up about it.
    *s.b.apps.live.lock().unwrap() = Some("c".repeat(40));
    let live = s.state().await.live.unwrap();
    assert_eq!((live.id, live.subject), ("c".repeat(40), None));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_that_deploys_nowhere_has_no_state() {
    let s = Site::new("notes").await;
    let other = s.b.projects().join("plain");
    std::fs::create_dir(&other).unwrap();
    let at = CodeLocation {
        wsl_distro: None,
        root: other.to_string_lossy().into_owned(),
    };
    let db = s.b.d.scopes.local().db;
    let plain = db.create_code_session_in(&at, None, None, None).unwrap().id;
    assert_eq!(publish::state(&s.b.d, &plain).await.unwrap(), None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_says_why_nothing_is_known() {
    // The mock lists `notes` alone among the apps this connection may use.
    let s = Site::new("game").await;
    s.b.apps.fail_next("app_status");
    let state = s.state().await;
    assert_eq!(state.problem, Some(DeployProblem::NoGrant));
    assert_eq!(state.uncommitted, 0);
    s.b.apps.fail_next("app_connect");
    let e = targets::reconnect(&s.b.d, &s.session).await.unwrap_err();
    assert!(e.contains("open Connections"), "{e}");

    let s = Site::new("notes").await;
    s.b.apps.fail_next("app_status");
    let state = s.state().await;
    assert_eq!(state.problem, Some(DeployProblem::Refused));
    assert_eq!(state.detail.as_deref(), Some("app_status went wrong"));
    // Asleep: its commits are known, and it can't publish.
    s.b.apps.fail_next("app_sync_status");
    let state = s.state().await;
    assert_eq!((state.problem, state.sync), (None, None));
    assert_eq!(state.detail.as_deref(), Some("app_sync_status went wrong"));

    let Site { b, session, .. } = s;
    b.server.stop().await;
    let state = publish::state(&b.d, &session).await.unwrap().unwrap();
    assert_eq!(state.problem, Some(DeployProblem::Offline));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_commit_shown_goes_live_though_a_newer_one_was_pushed() {
    let s = Site::new("notes").await;
    let shown = s.state().await.preview.unwrap().id;
    s.commit("later.txt");
    git(&s.root, &["push", "-q", "toolchest", "main"]);
    assert_ne!(s.b.apps.head("notes").unwrap(), shown);

    let mut events = s.b.bus.subscribe();
    let ended = s.publish(&shown).await;
    assert_eq!(ended.outcome, DeployOutcome::Done, "{:?}", ended.error);
    assert_eq!(s.b.apps.last_args("app_promote")["ref"], shown);
    assert_eq!(s.state().await.live.unwrap().id, shown);
    let mut told = false;
    while let Some(event) = events.try_recv() {
        told |=
            matches!(event.event, CoreEvent::DeployPublishing { ref app, .. } if app == "notes");
    }
    assert!(told);

    for bad in ["main", "", &shown[..10]] {
        let refused = publish::publish(&s.b.d, s.args(bad)).await;
        assert!(refused.unwrap_err().contains("full commit id"));
    }
    assert_eq!(s.b.apps.called("app_promote"), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_build_answers_with_its_log() {
    let s = Site::new("notes").await;
    let commit = s.b.apps.head("notes").unwrap();
    s.b.apps.fail_next_job();
    let ended = s.publish(&commit).await;
    assert_eq!(ended.outcome, DeployOutcome::Failed);
    assert_eq!(ended.error.as_deref(), Some("The build failed."));
    assert!(ended.log_tail.unwrap().contains("oops"));
    assert_eq!(s.state().await.live, None);

    // Refused before there is a job, and the next one works.
    s.b.apps.fail_next("app_promote");
    let ended = s.publish(&commit).await;
    assert_eq!(ended.error.as_deref(), Some("app_promote went wrong"));
    assert_eq!(s.publish(&commit).await.outcome, DeployOutcome::Done);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_stops_the_job() {
    let s = Site::new("notes").await;
    let commit = s.b.apps.head("notes").unwrap();
    s.b.apps.hold_next_job();
    let (d, args) = (s.b.d.clone(), s.args(&commit));
    let id = args.id.clone();
    let running = tokio::spawn(async move { publish::publish(&d, args).await });
    // Not `job_status`: making the app called that too.
    while s.b.apps.called("app_promote") == 0 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let twice = publish::publish(&s.b.d, s.args(&commit)).await;
    assert!(twice.unwrap_err().contains("already under way"));
    publish::cancel(&s.b.d, "another").unwrap();
    assert_eq!(s.b.apps.called("job_cancel"), 0);
    publish::cancel(&s.b.d, &id).unwrap();
    let ended = running.await.unwrap().unwrap();
    assert_eq!(ended.outcome, DeployOutcome::Cancelled);
    assert_eq!(s.b.apps.called("job_cancel"), 1);
    assert_eq!(s.state().await.live, None);
}

#[tokio::test]
async fn a_cancel_before_there_is_a_job_starts_none() {
    let s = Site::new("notes").await;
    let commit = s.b.apps.head("notes").unwrap();
    let args = s.args(&commit);
    let id = args.id.clone();
    // In this order: the cancel comes while the app is still looked up.
    let (ended, ()) = tokio::join!(
        biased;
        publish::publish(&s.b.d, args),
        async { publish::cancel(&s.b.d, &id).unwrap() },
    );
    assert_eq!(ended.unwrap().outcome, DeployOutcome::Cancelled);
    assert_eq!(s.b.apps.called("app_promote"), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_answer_is_not_called_a_failed_build() {
    let s = Site::new("notes").await;
    let commit = s.b.apps.head("notes").unwrap();
    s.b.apps.drop_poll.store(true, Ordering::SeqCst);
    let ended = s.publish(&commit).await;
    assert_eq!(ended.outcome, DeployOutcome::Failed);
    let error = ended.error.unwrap();
    assert!(!error.contains("build"), "{error}");
}
