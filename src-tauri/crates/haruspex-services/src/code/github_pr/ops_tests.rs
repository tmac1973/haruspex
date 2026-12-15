use super::*;
use crate::code::github_pr::commands::tests::{failed, FakeApi};
use crate::code::github_pr::watch::{BusPrSink, PrEvent, PrSink, PrWatcher};
use crate::code::github_pr::{PrApi, PrApiFactory};
use haruspex_core::events::{CoreEvent, EventBus};
use haruspex_core::scope::UserScopes;
use std::sync::{Arc, Mutex};

const URL: &str = "https://github.com/tmac1973/haruspex/pull/7";

/// What reached the sink inside the bus's.
#[derive(Default)]
struct Inner {
    pending: Mutex<Vec<String>>,
}

impl PrSink for Inner {
    fn changed(&self, _: &CodeSessionPr, _: Option<String>) {}
    fn event(&self, _: &CodeSessionPr, _: &PrEvent) {}
    fn pending(&self, row: &CodeSessionPr) {
        self.pending.lock().unwrap().push(row.session_id.clone());
    }
}

struct Setup {
    _dir: tempfile::TempDir,
    scopes: UserScopes,
    host: PrHost,
    inner: Arc<Inner>,
    bus: EventBus,
    ann: String,
    bob: String,
    /// Ann's session, in a folder whose `origin` is the PR's repository.
    session: String,
}

/// A server with users Ann and Bob, each in a file of their own, and a Code
/// session of Ann's in a git folder on github.com.
fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let instance = Arc::new(crate::db::InstanceDb::open_in_memory());
    let ann = instance.create_user("ann", "x", false, 0).unwrap().id;
    let bob = instance.create_user("bob", "x", false, 0).unwrap().id;
    let bus = EventBus::default();
    let scopes = UserScopes::with_user_files(instance, bus.clone(), dir.path().into(), None);

    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    for args in [
        &["init", "-q"][..],
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/tmac1973/haruspex.git",
        ],
    ] {
        let ok = std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }
    let session = scopes
        .get(Some(&ann))
        .unwrap()
        .db
        .create_code_session(repo.to_str().unwrap(), None, None)
        .unwrap()
        .id;

    let api: Arc<dyn PrApi> = Arc::new(FakeApi::open());
    let factory: PrApiFactory = Arc::new(move |_| api.clone());
    let inner = Arc::new(Inner::default());
    let sink_inner = inner.clone();
    let host = PrHost {
        scopes: scopes.clone(),
        factory,
        watcher: Arc::new(PrWatcher::default()),
        sink: Arc::new(move |scope| {
            Arc::new(BusPrSink {
                bus: scope.events.clone(),
                inner: sink_inner.clone(),
            }) as Arc<dyn PrSink>
        }),
    };
    Setup {
        _dir: dir,
        scopes,
        host,
        inner,
        bus,
        ann,
        bob,
        session,
    }
}

fn link_args(s: &Setup) -> CodePrLinkArgs {
    CodePrLinkArgs {
        session_id: s.session.clone(),
        url: URL.into(),
        mcp_server_id: None,
    }
}

fn switch(s: &Setup, enabled: bool) -> CodePrSwitchArgs {
    CodePrSwitchArgs {
        session_id: s.session.clone(),
        enabled,
    }
}

/// The PR rows published since `rx` subscribed: whose, and Auto-fix's switch.
fn published(rx: &mut haruspex_core::events::EventReceiver) -> Vec<(Option<String>, bool)> {
    let mut out = Vec::new();
    while let Some(e) = rx.try_recv() {
        if let CoreEvent::CodePrChanged { row, error, .. } = e.event {
            assert_eq!(error, None);
            out.push((e.user_id, row.auto_fix));
        }
    }
    out
}

/// Ann links her session's PR and turns Auto-fix on: each change is on the
/// bus as hers, and what Auto-fix holds goes to the sink inside, never on
/// the bus.
#[tokio::test]
async fn a_users_pr_changes_are_published_as_hers() {
    let s = setup();
    let ann = Some(s.ann.as_str());
    let mut rx = s.bus.subscribe();

    let row = link_url(&s.host, ann, link_args(&s)).await.unwrap();
    assert_eq!(row.number, 7);
    assert_eq!(get(&s.host, ann, &s.session).unwrap(), Some(row));

    let patch = CodeSessionPrPatch {
        pending: Some(vec![failed("abc", &["ci"])]),
        ..Default::default()
    };
    let db = s.scopes.get(ann).unwrap().db;
    db.patch_code_session_pr(&s.session, &patch).unwrap();
    assert!(auto_fix(&s.host, ann, switch(&s, true)).unwrap().auto_fix);

    let mine = Some(s.ann.clone());
    assert_eq!(published(&mut rx), [(mine.clone(), false), (mine, true)]);
    assert_eq!(*s.inner.pending.lock().unwrap(), vec![s.session.clone()]);

    poll_now(&s.host, ann, &s.session).unwrap();
    unlink(&s.host, ann, &s.session).unwrap();
    assert_eq!(get(&s.host, ann, &s.session).unwrap(), None);
}

/// Bob can't read, link or switch Ann's session's PR: it isn't in his tables.
#[tokio::test]
async fn another_users_session_is_out_of_reach() {
    let s = setup();
    let (ann, bob) = (Some(s.ann.as_str()), Some(s.bob.as_str()));
    link_url(&s.host, ann, link_args(&s)).await.unwrap();
    let mut rx = s.bus.subscribe();

    assert_eq!(get(&s.host, bob, &s.session).unwrap(), None);
    assert!(link_url(&s.host, bob, link_args(&s)).await.is_err());
    assert!(auto_fix(&s.host, bob, switch(&s, true)).is_err());
    assert!(auto_merge(&s.host, bob, switch(&s, true)).await.is_err());
    unlink(&s.host, bob, &s.session).unwrap();

    assert!(published(&mut rx).is_empty());
    assert!(get(&s.host, ann, &s.session).unwrap().is_some());
}
