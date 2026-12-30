//! Taking an app from someone: at once by the table, and what they still held
//! of it soon after, whatever they were doing and whether or not App Toolchest
//! answers.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Duration;

use haruspex_core::scope::UserScopes;
use serde_json::json;

use super::access::{NOT_PERMITTED, SOMEONE_ELSES};
use super::access_tests::{run, target, People, Project};
use super::apps::{self, GiveAppArgs};
use super::deploy_tests::git;
use super::provision::{self, DeployOutcome, DeployProvisionArgs};
use super::publish::{self, DeployPublishArgs};
use super::targets::Deploy;
use super::{takeover, work};

/// How Bob loses his app.
#[derive(Clone, Copy, Debug, PartialEq)]
enum How {
    Withdrawn,
    Removed,
    Given,
}

const ALL: [How; 3] = [How::Withdrawn, How::Removed, How::Given];

impl People {
    fn app_id(&self, app: &str) -> String {
        let mut all = self.owners().into_iter();
        all.find(|o| o.app == app).unwrap().app_id.unwrap()
    }

    async fn give(&self, app_id: &str, to: Option<&str>) -> Result<(), String> {
        let args = GiveAppArgs {
            app_id: app_id.into(),
            to: to.map(|name| self.id(name)),
        };
        apps::give(&self.b.d, args).await
    }

    /// Take `game` from Bob, without what follows.
    fn take(&self, how: How) {
        let db = self.b.d.scopes.instance();
        match how {
            How::Withdrawn => self.permit("bob", false),
            How::Removed => assert!(db.delete_user(&self.id("bob")).unwrap()),
            How::Given => {
                let row = self.owners().into_iter().find(|o| o.app == "game").unwrap();
                assert!(db.give_deploy_app(&row, Some(&self.id("eve"))).unwrap());
            }
        }
    }

    fn left(&self) -> usize {
        let db = self.b.d.scopes.instance();
        db.deploy_cleanups("srv-1").unwrap().len()
    }

    /// `app` as a new project of `name`'s, called `folder`.
    async fn open(&self, name: &str, app: &str, folder: &str) -> Result<Project, String> {
        let args = DeployProvisionArgs {
            id: format!("open-{folder}-{}", self.base.display()),
            template: String::new(),
            name: Some(folder.into()),
            open: Some(true),
            ..self.args(name, app)
        };
        let made = provision::start(&self.deploy(name), args).await?;
        match made.outcome {
            DeployOutcome::Done => Ok(self.opened(name, app, &made.root.unwrap())),
            _ => Err(made.error.unwrap_or_default()),
        }
    }

    /// The same server after a restart, with nothing it only remembered.
    fn restarted(&self) -> Deploy {
        let db = self.b.d.scopes.instance().clone();
        Deploy {
            scopes: UserScopes::with_user_files(
                db,
                self.b.bus.clone(),
                self.b.d.data_dir.clone(),
                None,
            ),
            ..self.b.d.clone()
        }
    }
}

/// The git access saved for Haruspex's projects.
fn saved(p: &People) -> usize {
    let dir = p.b.d.data_dir.join("app-toolchest/git");
    std::fs::read_dir(dir).map_or(0, |all| all.count())
}

async fn pushes(p: &Project) {
    let pushed = run("deploy_push", p).await.unwrap();
    assert_eq!(pushed["outcome"], "done", "{pushed}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_that_is_taken_is_the_next_ones_at_once_and_its_token_ends() {
    for how in ALL {
        let Some(p) = People::new().await else {
            return;
        };
        let bobs = p.project("bob", "game").await;
        let anns = p.open("ann", "game", "anns-copy").await.unwrap();
        let old = p.b.apps.tokens("game");
        let access = takeover::access_of(&p.b.d, &p.id("bob"));
        assert_eq!(access, [target(&bobs.d, "game").id]);

        p.take(how);
        assert!(run("deploy_push", &bobs).await.is_err(), "{how:?}");
        assert_eq!(p.b.apps.tokens("game"), old);
        if how == How::Removed {
            takeover::forget_access(&p.b.d, &access).await;
        }

        takeover::finish(&p.b.d).await.unwrap();
        assert_eq!(p.left(), 0);
        let new = p.b.apps.tokens("game");
        assert!(new.len() == 1 && !old.contains(&new[0]), "{how:?}");
        // The admin's project has the new token, and Bob's has nothing.
        pushes(&anns).await;
        assert_eq!(saved(&p), 1, "{how:?}");
        if how != How::Removed {
            assert!(bobs
                .d
                .scope()
                .unwrap()
                .db
                .deploy_targets()
                .unwrap()
                .is_empty());
            assert_eq!(git(&bobs.root, &["remote"]).1.trim(), "");
        }
        // The work in it is still theirs.
        assert!(Path::new(&bobs.root).join("AGENTS.md").exists());

        // Once is enough.
        let connected = p.b.apps.called("app_connect");
        takeover::finish(&p.b.d).await.unwrap();
        assert_eq!(p.b.apps.called("app_connect"), connected);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn while_app_toolchest_is_away_the_app_is_out_of_reach_and_the_rest_waits() {
    for how in ALL {
        let Some(p) = People::new().await else {
            return;
        };
        let bobs = p.project("bob", "game").await;
        let old = p.b.apps.tokens("game");
        p.b.apps.away.store(true, Ordering::SeqCst);
        p.take(how);
        assert!(takeover::finish(&p.b.d).await.is_err());
        assert_eq!(p.left(), 1);
        if how != How::Removed {
            // What is on this computer doesn't wait.
            assert!(bobs
                .d
                .scope()
                .unwrap()
                .db
                .deploy_targets()
                .unwrap()
                .is_empty());
            assert_eq!(saved(&p), 0);
        }
        let seen = apps::everyones(&p.b.d).await.unwrap();
        assert!(seen.problem.is_some());
        let next = (how == How::Given).then(|| p.id("eve"));
        assert_eq!(seen.apps.len(), 1, "{how:?}");
        assert_eq!(seen.apps[0].owner, next, "{how:?}");
        assert!(seen.apps[0].ending, "{how:?}");

        // It answers again, after a restart and with the work still to do.
        p.b.apps.away.store(false, Ordering::SeqCst);
        assert!(run("deploy_push", &bobs).await.is_err(), "{how:?}");
        assert_eq!(p.b.apps.tokens("game"), old);
        let again = p.restarted();
        // The first try fails on the way: it is done again.
        p.b.apps.lose_next("app_connect");
        assert!(takeover::finish(&again).await.is_err());
        takeover::finish(&again).await.unwrap();
        assert_eq!(p.left(), 0);
        assert_eq!(p.b.apps.tokens("game").len(), 1);
        let connected = p.b.apps.called("app_connect");
        takeover::finish(&again).await.unwrap();
        assert_eq!(p.b.apps.called("app_connect"), connected);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_push_and_a_publish_under_way_are_stopped() {
    for how in ALL {
        let Some(p) = People::new().await else {
            return;
        };
        let bobs = p.project("bob", "game").await;
        // Sent, and waiting to hear how the preview does.
        let answer = p.b.apps.delay_next("app_sync_status");
        let pushing = tokio::spawn(async move { run("deploy_push", &bobs).await });
        until(|| p.b.apps.called("app_sync_status") > 0).await;
        p.take(how);
        takeover::finish(&p.b.d).await.unwrap();
        assert_eq!(pushing.await.unwrap().unwrap_err(), SOMEONE_ELSES);
        answer.notify_one();
        assert_eq!(p.left(), 0);
    }
    for how in ALL {
        let Some(p) = People::new().await else {
            return;
        };
        let bobs = p.project("bob", "game").await;
        p.b.apps.hold_next_job();
        let args = DeployPublishArgs {
            id: format!("publish-{}", p.base.display()),
            session_id: bobs.session.clone(),
            commit: p.b.apps.head("game").unwrap(),
        };
        let publishing = tokio::spawn({
            let d = bobs.d.clone();
            async move { publish::publish(&d, args).await }
        });
        until(|| p.b.apps.called("job_status") > 1).await;
        p.take(how);
        takeover::finish(&p.b.d).await.unwrap();
        assert_eq!(p.b.apps.called("job_cancel"), 1, "{how:?}");
        let ended = json!(publishing.await.unwrap().unwrap());
        assert_eq!(ended["outcome"], "cancelled", "{ended}");
        assert_eq!(*p.b.apps.live.lock().unwrap(), None);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_being_made_goes_to_the_admins() {
    let Some(p) = People::new().await else {
        return;
    };
    p.b.apps.hold_next_job();
    let (bob, args) = (p.deploy("bob"), p.args("bob", "game"));
    let id = args.id.clone();
    let making = tokio::spawn({
        let bob = bob.clone();
        async move { provision::start(&bob, args).await.unwrap() }
    });
    until(|| p.b.apps.called("job_status") > 0).await;
    p.take(How::Withdrawn);
    takeover::finish(&p.b.d).await.unwrap();
    let ended = making.await.unwrap();
    assert_ne!(ended.outcome, DeployOutcome::Done, "{ended:?}");
    assert_eq!((p.left(), saved(&p)), (0, 0));
    p.permit("bob", true);
    // Nothing is left to go on with.
    assert!(provision::retry(&bob, &id).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_jobs_an_agent_started_are_stopped_with_the_rest() {
    let Some(p) = People::new().await else {
        return;
    };
    p.project("bob", "game").await;
    p.project("bob", "other").await;
    let bob = p.id("bob");
    work::started(&bob, "game", "job-1");
    work::started(&bob, "other", "job-2");
    let id = p.app_id("game");
    p.give(&id, Some("eve")).await.unwrap();
    until(|| p.left() == 0).await;
    assert_eq!(p.b.apps.last_args("job_cancel"), json!({"job_id": "job-1"}));
    assert_eq!(p.b.apps.called("job_cancel"), 1);
    // His other app is still his.
    assert_eq!(p.owned().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_new_owner_opens_the_app_and_no_late_clean_up_ends_their_token() {
    let Some(p) = People::new().await else {
        return;
    };
    p.project("bob", "game").await;
    let old = p.b.apps.tokens("game");
    p.limit(1);
    p.project("eve", "own").await;
    // Eve has as many as she may: an admin gives her one all the same.
    p.take(How::Given);

    // Still to be ended, and it can't be: she waits, and gets no token that
    // would end later.
    p.b.apps.fail_next("app_connect");
    let refused = p.open("eve", "game", "early").await.err().unwrap();
    assert!(refused.contains("went wrong"), "{refused}");
    assert_eq!(p.b.apps.tokens("game"), old);
    let eves = p.open("eve", "game", "mine").await.unwrap();
    let new = p.b.apps.tokens("game");
    assert!(!new.contains(&old[0]));
    takeover::finish(&p.b.d).await.unwrap();
    assert_eq!(p.b.apps.tokens("game"), new);

    let row = target(&eves.d, "game");
    assert_eq!(row.live_url.as_deref(), Some("http://game.localhost"));
    pushes(&eves).await;
    let published = run("deploy_publish", &eves).await.unwrap();
    assert_eq!(published["outcome"], "done", "{published}");
    // Someone else, and the one before, can't open it.
    assert_eq!(
        p.open("bob", "game", "back").await.err().unwrap(),
        SOMEONE_ELSES
    );
    assert_eq!(
        p.open("kim", "game", "kims").await.err().unwrap(),
        NOT_PERMITTED
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn only_an_app_with_code_opens_and_only_as_a_new_project() {
    let Some(p) = People::new().await else {
        return;
    };
    let root = p.repository("bob", "site");
    let args = DeployProvisionArgs {
        folder: root.clone(),
        name: None,
        ..p.args("bob", "game")
    };
    provision::start(&p.deploy("bob"), args.clone())
        .await
        .unwrap();
    let refused = p.open("bob", "game", "second").await.err().unwrap();
    assert!(refused.contains("no code"), "{refused}");
    let args = DeployProvisionArgs {
        open: Some(true),
        ..args
    };
    assert!(provision::start(&p.deploy("bob"), args).await.is_err());
    // It can be open twice, and both push.
    pushes(&p.opened("bob", "game", &root)).await;
    let second = p.open("bob", "game", "second").await.unwrap();
    pushes(&second).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn admins_see_whose_each_app_is_and_a_person_only_their_own() {
    let Some(p) = People::new().await else {
        return;
    };
    p.project("bob", "game").await;
    p.project("ann", "site").await;
    p.b.apps.list_all.store(true, Ordering::SeqCst);
    p.limit(2);

    let bobs = apps::mine(&p.deploy("bob")).await.unwrap();
    assert_eq!(
        (bobs.apps, bobs.limit, bobs.used),
        (vec!["game".into()], Some(2), 1)
    );
    let eves = apps::mine(&p.deploy("eve")).await.unwrap();
    assert!(eves.apps.is_empty());
    let anns = apps::mine(&p.deploy("ann")).await.unwrap();
    assert_eq!((anns.apps.len(), anns.limit), (2, None));
    assert_eq!(
        apps::mine(&p.deploy("kim")).await.unwrap_err(),
        NOT_PERMITTED
    );

    let whose = |seen: &apps::DeployedApps, app: &str| {
        let mut all = seen.apps.iter();
        all.find(|a| a.app == app).unwrap().owner.clone()
    };
    let seen = apps::everyones(&p.b.d).await.unwrap();
    assert_eq!(seen.problem, None);
    assert_eq!(whose(&seen, "game"), Some(p.id("bob")));
    assert_eq!(whose(&seen, "site"), None);

    // An admin's app goes to someone who may deploy, and to nobody else.
    let mut all = seen.apps.iter();
    let site = all
        .find(|a| a.app == "site")
        .unwrap()
        .app_id
        .clone()
        .unwrap();
    assert!(p.give(&site, Some("kim")).await.is_err());
    assert!(p.give("nothing", Some("eve")).await.is_err());
    p.give(&site, Some("eve")).await.unwrap();
    assert_eq!(apps::mine(&p.deploy("eve")).await.unwrap().apps, ["site"]);
    // And back to the admins.
    p.give(&site, Some("ann")).await.unwrap();
    let seen = apps::everyones(&p.b.d).await.unwrap();
    assert_eq!(whose(&seen, "site"), None);
    until(|| p.left() == 0).await;
}

async fn until(done: impl Fn() -> bool) {
    for _ in 0..400 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("it never came to that");
}

#[tokio::test]
async fn what_is_left_is_done_as_soon_as_the_connection_is_back() {
    let Some(p) = People::new().await else {
        return;
    };
    p.project("bob", "game").await;
    p.b.apps.away.store(true, Ordering::SeqCst);
    p.take(How::Given);
    let back = || async { p.b.apps.away.store(false, Ordering::SeqCst) };
    // Well before the next look, a minute later.
    let watching = takeover::watch(p.b.d.clone(), back);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(10), watching).await;
    assert_eq!(p.left(), 0);
}
