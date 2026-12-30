//! Who may deploy, and to which apps: every deploy command as each kind of
//! user, against a mock App Toolchest, with git in the real sandbox. Where
//! this computer has no sandbox, the tests that need it are skipped.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

use haruspex_core::db::types::CodeLocation;
use haruspex_core::db::{DeployOwner, DeployTarget, UserPatch};
use haruspex_core::scope::UserScopes;
use haruspex_core::settings::{put_section_value, SettingsSection};
use haruspex_core::workspaces::Workspaces;
use serde_json::{json, Value};

use super::access::{self, Standing, NOT_PERMITTED, SOMEONE_ELSES};
use super::apps;
use super::credentials;
use super::deploy_tests::{fail_saving, git, name_in, Bench};
use super::existing::{self, DeployAdoptArgs, DeployFolderArgs};
use super::provision::{self, DeployOutcome, DeployProvisionArgs, DeployProvisioned};
use super::publish::{self, DeployProblem, DeployPublishArgs};
use super::takeover;
use super::targets::{self, Deploy, UserFolders};
use super::upload::{self, DeployPushArgs};
use super::AppToolchestState;

/// A server with an admin, `ann`; `bob` and `eve`, who may deploy; and
/// `kim`, who may not.
pub(super) struct People {
    pub b: Bench,
    pub base: PathBuf,
}

impl People {
    /// None where git can't be confined.
    pub async fn new() -> Option<Self> {
        let probe = crate::command_sandbox::command_sandbox_probe().await;
        if !cfg!(target_os = "linux") || !probe.available {
            crate::command_sandbox::skip_sandbox_test(&probe.reason.unwrap_or_default());
            return None;
        }
        let mut b = Bench::new().await;
        let db = b.d.scopes.instance().clone();
        for name in ["ann", "bob", "eve", "kim"] {
            db.create_user(name, "h", name == "ann", 1).unwrap();
        }
        let base = b.projects().join("people");
        let workspaces = Workspaces::new(&base);
        workspaces.prepare(&db).unwrap();
        b.d.scopes = UserScopes::with_user_files(db, b.bus.clone(), b.d.data_dir.clone(), None);
        b.d.folders = UserFolders {
            workspaces: Some(workspaces),
            hidden: vec![b.d.data_dir.clone()],
        };
        let people = Self { b, base };
        people.permit("bob", true);
        people.permit("eve", true);
        Some(people)
    }

    pub fn id(&self, name: &str) -> String {
        let users = self.b.d.scopes.instance().list_users().unwrap();
        users.into_iter().find(|u| u.name == name).unwrap().id
    }

    pub fn permit(&self, name: &str, may_deploy: bool) {
        let patch = UserPatch {
            may_deploy: Some(may_deploy),
            ..Default::default()
        };
        let db = self.b.d.scopes.instance();
        db.update_user(&self.id(name), &patch).unwrap();
    }

    pub fn limit(&self, apps: u32) {
        let code = json!({ "deployMaxAppsPerUser": apps });
        put_section_value(self.b.d.scopes.instance(), SettingsSection::Code, &code).unwrap();
    }

    pub fn deploy(&self, name: &str) -> Deploy {
        Deploy {
            user: Some(self.id(name)),
            ..self.b.d.clone()
        }
    }

    fn folder(&self, name: &str) -> String {
        self.base.join(name).to_str().unwrap().to_string()
    }

    pub fn args(&self, name: &str, app: &str) -> DeployProvisionArgs {
        DeployProvisionArgs {
            folder: self.folder(name),
            ..self.b.args(app, app)
        }
    }

    pub async fn make(&self, name: &str, app: &str) -> DeployProvisioned {
        let args = self.args(name, app);
        provision::start(&self.deploy(name), args).await.unwrap()
    }

    /// A project of `name`'s that has `app`, and its session.
    pub async fn project(&self, name: &str, app: &str) -> Project {
        let made = self.make(name, app).await;
        assert_eq!(made.outcome, DeployOutcome::Done, "{made:?}");
        self.opened(name, app, &made.root.unwrap())
    }

    pub fn opened(&self, name: &str, app: &str, root: &str) -> Project {
        let d = self.deploy(name);
        Project {
            session: session(&d, root),
            root: root.to_string(),
            app: app.to_string(),
            d,
        }
    }

    /// A repository of `name`'s own, with a commit.
    pub fn repository(&self, name: &str, folder: &str) -> String {
        let root = self.base.join(name).join(folder);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("main.js"), "1\n").unwrap();
        let root = root.to_str().unwrap().to_string();
        assert!(git(&root, &["init", "-q", "-b", "main"]).0);
        assert!(git(&root, &["add", "."]).0);
        assert!(git(&root, &["commit", "-q", "-m", "first"]).0);
        root
    }

    pub fn owners(&self) -> Vec<DeployOwner> {
        self.b.d.scopes.instance().deploy_owners("srv-1").unwrap()
    }

    /// Who owns what, in order: the app, and whether it is known to be there.
    pub fn owned(&self) -> Vec<(String, bool)> {
        let all = self.owners().into_iter();
        all.map(|o| (o.app, o.app_id.is_some())).collect()
    }
}

pub(super) struct Project {
    pub d: Deploy,
    pub session: String,
    pub root: String,
    pub app: String,
}

pub(super) fn session(d: &Deploy, root: &str) -> String {
    let at = CodeLocation {
        wsl_distro: None,
        root: root.into(),
    };
    let db = d.scope().unwrap().db;
    db.create_code_session_in(&at, None, None, None).unwrap().id
}

pub(super) fn target(d: &Deploy, app: &str) -> DeployTarget {
    let all = d.scope().unwrap().db.deploy_targets().unwrap();
    all.into_iter().find(|t| t.app == app).unwrap()
}

/// Every deploy command a browser can send, in an order in which each works
/// for someone who may use the app. The commands' own tests check that none is
/// missing.
pub const COMMANDS: &[&str] = &[
    "deploy_target_get",
    "deploy_templates",
    "deploy_apps",
    "deploy_folder",
    "deploy_repository_create",
    "deploy_state",
    "deploy_publish",
    "deploy_publish_cancel",
    "deploy_changes",
    "deploy_push",
    "deploy_reconnect",
    "deploy_target_forget",
    "deploy_adopt",
    "deploy_provision_start",
    "deploy_provision_retry",
    "deploy_provision_cancel",
];

/// Run the browser's command `cmd` on `p`.
pub(super) async fn run(cmd: &str, p: &Project) -> Result<Value, String> {
    let (d, folder) = (&p.d, p.root.clone());
    let session = p.session.clone();
    let at = DeployFolderArgs {
        folder: folder.clone(),
        wsl_distro: None,
    };
    let id = format!("{folder}-op");
    Ok(match cmd {
        "deploy_target_get" => json!(targets::get(d, &session).await?),
        "deploy_templates" => json!(provision::templates(d).await?),
        "deploy_apps" => json!(apps::mine(d).await?),
        "deploy_folder" => json!(existing::look(d, &at).await?),
        "deploy_repository_create" => json!(existing::create_repository(d, &at).await?),
        "deploy_state" => json!(publish::state(d, &session).await?),
        "deploy_publish" => {
            let args = DeployPublishArgs {
                id,
                session_id: session,
                commit: "a".repeat(40),
            };
            json!(publish::publish(d, args).await?)
        }
        "deploy_publish_cancel" => json!(publish::cancel(d, &id)?),
        "deploy_changes" => json!(upload::changes(d, &session).await?),
        "deploy_push" => {
            // Whoever may not use the app has nothing committed either.
            let new = Path::new(&folder).join("pushed.txt");
            std::fs::write(new, uuid::Uuid::new_v4().to_string()).unwrap();
            let args = DeployPushArgs {
                session_id: session,
                message: Some("Add a file".into()),
                files: None,
                agreed: None,
            };
            json!(upload::push(d, args).await?)
        }
        "deploy_reconnect" => json!(targets::reconnect(d, &session).await?),
        "deploy_target_forget" => json!(targets::forget(d, &session).await?),
        "deploy_adopt" => {
            let args = DeployAdoptArgs {
                folder,
                wsl_distro: None,
                branch: "main".into(),
            };
            json!(existing::adopt(d, &args).await?)
        }
        "deploy_provision_start" => {
            let parent = Path::new(&folder).parent().unwrap();
            let args = DeployProvisionArgs {
                id,
                app: p.app.clone(),
                template: "static".into(),
                folder: parent.to_str().unwrap().into(),
                wsl_distro: None,
                name: Some("another".into()),
                branch: None,
                open: None,
            };
            json!(provision::start(d, args).await?)
        }
        "deploy_provision_retry" => json!(provision::retry(d, &id).await?),
        "deploy_provision_cancel" => json!(provision::cancel(d, &id).await?),
        other => panic!("{other} isn't in the table: say who may run it"),
    })
}

/// Each command does its work for `p`, who may use its app.
pub(super) async fn all_work(p: &Project) {
    for cmd in COMMANDS {
        let url = target_url(p);
        let answer = run(cmd, p).await;
        let v = answer.clone().unwrap_or_default();
        match *cmd {
            "deploy_target_get" => assert_eq!(v["app"], p.app.as_str()),
            "deploy_folder" => assert_eq!(v["target"]["app"], p.app.as_str()),
            "deploy_state" => assert_eq!(
                (&v["problem"], &v["sync"]),
                (&json!(null), &json!("synced"))
            ),
            "deploy_publish" => assert_eq!(v["outcome"], "done", "{v}"),
            "deploy_changes" => assert_eq!(v["blocked"], json!(null), "{answer:?}"),
            "deploy_push" => {
                assert_eq!(
                    (&v["outcome"], &v["new"]),
                    (&json!("done"), &json!(true)),
                    "{answer:?}"
                )
            }
            "deploy_reconnect" | "deploy_adopt" => {
                assert_eq!(v["target"]["app"], p.app.as_str(), "{answer:?}")
            }
            // The name is taken: by them.
            "deploy_provision_start" => assert_eq!(v["outcome"], "failed", "{v}"),
            "deploy_provision_retry" => assert_eq!(v["step"], "create", "{v}"),
            "deploy_target_forget" => {
                assert_eq!((&v["target"], &v["notice"]), (&json!(null), &json!(null)));
                // As an older set-up left one, for the next command.
                assert!(git(&p.root, &["remote", "add", "toolchest", &url]).0);
            }
            _ => assert!(answer.is_ok(), "{cmd}: {answer:?}"),
        }
    }
}

fn target_url(p: &Project) -> String {
    let all = p.d.scope().unwrap().db.deploy_targets().unwrap();
    all.into_iter()
        .next()
        .map(|t| t.git_url)
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_desktop_an_admin_and_the_owner_may_run_every_command() {
    let desktop = Bench::new().await;
    let root = desktop.make("game", "game").await.root.unwrap();
    name_in(&root);
    all_work(&Project {
        session: desktop.session(&root),
        d: desktop.d.clone(),
        root,
        app: "game".into(),
    })
    .await;

    let Some(p) = People::new().await else {
        return;
    };
    all_work(&p.project("ann", "admins").await).await;
    // An admin's app has no owner.
    assert!(p.owners().is_empty());
    all_work(&p.project("bob", "game").await).await;
    assert_eq!(p.owned(), [("game".to_string(), true)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_permission_every_command_is_refused() {
    let Some(p) = People::new().await else {
        return;
    };
    let bobs = p.project("bob", "game").await;
    let root = p.repository("kim", "site");
    let kims = p.opened("kim", "game", &root);
    // Taken away again, the owner has it no more either.
    p.permit("bob", false);
    let calls = p.b.apps.calls.lock().unwrap().len();
    for project in [&kims, &bobs] {
        for cmd in COMMANDS {
            let refused = run(cmd, project).await.unwrap_err();
            assert_eq!(refused, NOT_PERMITTED, "{cmd}");
        }
        assert_eq!(access::status(&project.d).await.unwrap_err(), NOT_PERMITTED);
    }
    assert_eq!(p.b.apps.calls.lock().unwrap().len(), calls);
    // Given back, what they had before stays the admins'.
    p.permit("bob", true);
    assert!(p.owners().is_empty());
    assert_eq!(run("deploy_push", &bobs).await.unwrap_err(), SOMEONE_ELSES);
    takeover::finish(&p.b.d).await.unwrap();
    all_work(&p.project("bob", "third").await).await;
}

/// Each command on `p`, whose app is someone else's: nothing of the app is
/// shown, and nothing happens to it.
async fn none_work(people: &People, p: &Project) {
    let apps = &people.b.apps;
    let before = (apps.tokens(&p.app), apps.head(&p.app));
    let saved = target(&p.d, &p.app);
    let connected = apps.called("app_connect");
    for cmd in COMMANDS {
        // Cleaning up belongs to the commands that begin anew.
        p.d.scope().unwrap().db.put_deploy_target(&saved).unwrap();
        let answer = run(cmd, p).await;
        let v = answer.clone().unwrap_or_default();
        match *cmd {
            "deploy_target_get" | "deploy_state" => assert_eq!(answer, Ok(json!(null)), "{cmd}"),
            "deploy_folder" => {
                assert_eq!(
                    (&v["repository"], &v["target"]),
                    (&json!(true), &json!(null))
                );
            }
            "deploy_publish"
            | "deploy_changes"
            | "deploy_push"
            | "deploy_reconnect"
            | "deploy_target_forget" => {
                assert_eq!(answer.unwrap_err(), SOMEONE_ELSES, "{cmd}");
            }
            // What was left of the app went with its remote.
            "deploy_adopt" => assert!(answer.is_err()),
            "deploy_provision_start" | "deploy_provision_retry" => {
                assert_eq!(v["error"], format!("The name {} is taken.", p.app), "{v}");
            }
            _ => assert!(answer.is_ok(), "{cmd}: {answer:?}"),
        }
    }
    assert_eq!((apps.tokens(&p.app), apps.head(&p.app)), before);
    assert_eq!(apps.called("app_connect"), connected);
    assert_eq!(apps.called("app_promote"), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn someone_elses_app_opens_to_no_command() {
    let Some(p) = People::new().await else {
        return;
    };
    let bobs = p.project("bob", "game").await;
    let root = p.repository("eve", "site");
    let eves = p.opened("eve", "game", &root);
    // A row and a remote that point at it, however they came to be.
    let mut row = target(&bobs.d, "game");
    row.id = "eves".into();
    row.repo_dir = format!("{root}/.git");
    let url = row.git_url.clone();
    eves.d.scope().unwrap().db.put_deploy_target(&row).unwrap();
    assert!(git(&root, &["remote", "add", "toolchest", &url]).0);
    none_work(&p, &eves).await;

    // A remote alone: it is taken over by the app's own user only, and
    // nobody else hears that there is such an app.
    let other = p.opened("eve", "game", &p.repository("eve", "other"));
    assert!(git(&other.root, &["remote", "add", "toolchest", &url]).0);
    assert_eq!(
        run("deploy_adopt", &other).await.unwrap_err(),
        SOMEONE_ELSES
    );
    let seen = run("deploy_folder", &other).await.unwrap();
    assert_eq!(seen["remote"], json!({ "app": null }));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_app_with_a_deleted_ones_name_is_not_the_old_owners() {
    let Some(p) = People::new().await else {
        return;
    };
    let bobs = p.project("bob", "game").await;
    let anns = p.project("ann", "site").await;
    p.b.apps.delete("game");
    let new = p.make("ann", "game").await;
    let new = p.opened("ann", "game", &new.root.unwrap());
    // Nothing has cleaned up: the row still says it is Bob's.
    assert_eq!(p.owned(), [("game".to_string(), true)]);
    none_work(&p, &bobs).await;

    // A new token of the admin's reaches no project of the old owner's.
    let old = target_file(&p, &bobs.d);
    let given = run("deploy_reconnect", &new).await.unwrap();
    assert_eq!(given["notice"], json!(null));
    assert_eq!(target_file(&p, &bobs.d), old);
    assert!(run("deploy_state", &anns).await.is_ok());
}

/// The credentials saved for `d`'s projects.
fn target_file(p: &People, d: &Deploy) -> Vec<Option<String>> {
    let all = d.scope().unwrap().db.deploy_targets().unwrap();
    let dir = p.b.d.data_dir.join("app-toolchest/git");
    let read = |t: DeployTarget| std::fs::read_to_string(dir.join(t.id)).ok();
    all.into_iter().map(read).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn asking_for_a_taken_name_gives_nothing_while_the_answer_is_out_or_lost() {
    let Some(p) = People::new().await else {
        return;
    };
    p.project("ann", "game").await;
    let eve = p.deploy("eve");

    let answer = p.b.apps.delay_next("apps_create");
    let args = p.args("eve", "game");
    let asking = tokio::spawn({
        let eve = eve.clone();
        async move { provision::start(&eve, args).await.unwrap() }
    });
    until(|| p.b.apps.called("apps_create") == 2).await;
    assert_eq!(p.owned(), [("game".to_string(), false)]);
    let now = access::standing(&eve, "game").await.unwrap();
    assert!(matches!(now, Standing::SomeoneElses), "{now:?}");
    answer.notify_one();
    let made = asking.await.unwrap();
    assert_eq!(made.error.as_deref(), Some("The name game is taken."));
    assert!(p.owners().is_empty());

    p.b.apps.lose_next("apps_create");
    let args = DeployProvisionArgs {
        id: "again".into(),
        ..p.args("eve", "game")
    };
    let made = provision::start(&eve, args).await.unwrap();
    assert_eq!(
        (made.outcome, made.app_made),
        (DeployOutcome::Failed, false)
    );
    assert!(p.owners().is_empty());
    assert_eq!(p.b.apps.called("app_connect"), 1);
}

async fn until(done: impl Fn() -> bool) {
    for _ in 0..600 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("it never came to that");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_answer_is_settled_by_the_request_and_nothing_is_made_twice() {
    let Some(p) = People::new().await else {
        return;
    };
    p.b.apps.lose_next("apps_create");
    p.project("bob", "one").await;
    assert_eq!(p.owned(), [("one".to_string(), true)]);

    // Nor does App Toolchest say what came of it: the place stays kept.
    p.b.apps.lose_next("apps_create");
    p.b.apps.lose_next("apps_lookup");
    let failed = p.make("bob", "two").await;
    assert_eq!(failed.outcome, DeployOutcome::Failed);
    let (one, two) = ("one".to_string(), "two".to_string());
    assert_eq!(p.owned(), [(one.clone(), true), (two.clone(), false)]);
    let bob = p.deploy("bob");
    let done = provision::retry(&bob, &p.args("bob", "two").id).await;
    assert_eq!(done.unwrap().outcome, DeployOutcome::Done);
    assert_eq!(p.owned(), [(one, true), (two, true)]);
    assert_eq!(p.b.apps.called("apps_create"), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_owner_that_couldnt_be_saved_is_found_again() {
    let Some(p) = People::new().await else {
        return;
    };
    let db = rusqlite::Connection::open(p.b.dir.path().join("test.db")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER no BEFORE UPDATE ON deploy_owners
         BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
    )
    .unwrap();
    let failed = p.make("bob", "game").await;
    assert_eq!(failed.outcome, DeployOutcome::Failed);
    assert_eq!(p.owned(), [("game".to_string(), false)]);
    db.execute_batch("DROP TRIGGER no;").unwrap();
    let bob = p.deploy("bob");
    let done = provision::retry(&bob, &p.args("bob", "game").id).await;
    assert_eq!(done.unwrap().outcome, DeployOutcome::Done);
    assert_eq!(p.owned(), [("game".to_string(), true)]);
    assert_eq!(p.b.apps.called("apps_create"), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_limit_counts_what_is_there_and_what_is_being_made() {
    let Some(p) = People::new().await else {
        return;
    };
    p.limit(1);
    // Two at once: one gets the place.
    let (a, b) = tokio::join!(p.make("bob", "one"), p.make("bob", "two"));
    let done = [&a, &b].map(|m| m.outcome == DeployOutcome::Done);
    assert_eq!(done.iter().filter(|d| **d).count(), 1, "{a:?} {b:?}");
    let refused = if done[0] { b } else { a };
    let why = "You already have an app, and each person may have one.";
    assert_eq!(refused.error.as_deref(), Some(why));
    let name = p.owned()[0].0.clone();

    // Others have their own, and an admin none.
    p.project("eve", "eves").await;
    p.project("ann", "anns").await;
    p.project("ann", "more").await;

    // One deleted on App Toolchest frees its place.
    p.b.apps.delete(&name);
    p.project("bob", "next").await;
    let owned = p.owned();
    let names: Vec<&str> = owned.iter().map(|(a, _)| a.as_str()).collect();
    assert_eq!(names, ["eves", "next"]);

    // A limit of nothing is still one.
    p.limit(0);
    assert_eq!(p.make("eve", "x").await.error.as_deref(), Some(why));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_that_wasnt_made_takes_no_place_and_one_that_stayed_does() {
    let Some(p) = People::new().await else {
        return;
    };
    p.limit(1);
    let bob = p.deploy("bob");
    p.b.apps.fail_next_job();
    assert_eq!(p.make("bob", "one").await.outcome, DeployOutcome::Failed);
    assert!(p.owners().is_empty());

    p.b.apps.hold_next_job();
    let args = p.args("bob", "two");
    let id = args.id.clone();
    let making = tokio::spawn({
        let bob = bob.clone();
        async move { provision::start(&bob, args).await.unwrap() }
    });
    until(|| p.b.apps.called("job_status") > 1).await;
    assert_eq!(p.owned(), [("two".to_string(), true)]);
    provision::cancel(&bob, &id).await.unwrap();
    assert_eq!(making.await.unwrap().outcome, DeployOutcome::Cancelled);
    assert!(p.owners().is_empty());

    // Reported as failed, and there all the same.
    p.b.apps.keep_failed.store(true, Ordering::SeqCst);
    p.b.apps.fail_next_job();
    assert_eq!(p.make("bob", "three").await.outcome, DeployOutcome::Failed);
    assert_eq!(p.owned(), [("three".to_string(), true)]);
    assert!(p
        .make("bob", "four")
        .await
        .error
        .unwrap()
        .contains("already have"));
}

#[tokio::test(flavor = "multi_thread")]
async fn only_an_app_that_is_gone_loses_its_owner() {
    let Some(p) = People::new().await else {
        return;
    };
    let bobs = p.project("bob", "game").await;
    let kept = p.owners();
    let problem = |state: Value| state["problem"].clone();

    p.b.apps.no_access.lock().unwrap().push("game".into());
    let state = run("deploy_state", &bobs).await.unwrap();
    assert_eq!(problem(state), json!(DeployProblem::NoGrant));
    let why = run("deploy_reconnect", &bobs).await.unwrap_err();
    assert_eq!(why, access::no_access("game"));
    p.b.apps.no_access.lock().unwrap().clear();

    p.b.apps.fail_next("apps_lookup");
    let state = run("deploy_state", &bobs).await.unwrap();
    assert_eq!(problem(state), json!(DeployProblem::Refused));
    p.b.apps.lose_next("apps_lookup");
    let state = run("deploy_state", &bobs).await.unwrap();
    assert_eq!(problem(state), json!(DeployProblem::Offline));
    p.b.apps.lose_next("apps_lookup");
    assert!(run("deploy_publish", &bobs)
        .await
        .is_err_and(|e| e.contains("answer")));

    assert_eq!(p.owners(), kept);
    p.b.apps.delete("game");
    assert_eq!(run("deploy_state", &bobs).await, Ok(json!(null)));
    assert!(p.owners().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn owners_stay_when_the_server_is_connected_again() {
    let Some(mut p) = People::new().await else {
        return;
    };
    p.project("bob", "game").await;
    let kept = p.owners();
    // Disconnected, and connected at the same address.
    let connection = json!({ "integrations": { "mcp": { "servers": [] } } });
    let db = p.b.d.scopes.instance().clone();
    put_section_value(&db, SettingsSection::Integrations, &connection).unwrap();
    let root = p.folder("bob") + "/game";
    let away = p.opened("bob", "game", &root);
    let state = run("deploy_state", &away).await.unwrap();
    assert_eq!(state["problem"], json!(DeployProblem::NotConnected));
    p.b.save_connection(&p.b.apps, None, Some("srv-1"));
    assert!(run("deploy_reconnect", &away).await.is_ok());
    // And at a new one.
    p.b.move_server(None).await;
    let moved = p.opened("bob", "game", &root);
    let given = run("deploy_reconnect", &moved).await.unwrap();
    assert_eq!(given["target"]["gitUrl"], p.b.apps.git_url("game"));
    assert_eq!(p.owners(), kept);
    all_work(&moved).await;

    // Another server's app of that name is another app.
    p.b.set_toolchest_id(Some("srv-2"));
    assert_eq!(run("deploy_target_get", &moved).await, Ok(json!(null)));
    assert_eq!(p.owners(), kept);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_project_has_the_starter_code_and_no_way_to_the_token() {
    let Some(p) = People::new().await else {
        return;
    };
    let bobs = p.project("bob", "game").await;
    let root = Path::new(&bobs.root);
    let starter = std::fs::read_to_string(root.join("AGENTS.md")).unwrap();
    assert_eq!(starter, "rules\n");
    let said = |args: &[&str]| git(&bobs.root, args).1.trim().to_string();
    assert_eq!(said(&["remote", "-v"]).lines().count(), 2);
    assert_eq!(
        said(&["remote", "get-url", "toolchest"]),
        p.b.apps.git_url("game")
    );
    assert_eq!(
        said(&["rev-parse", "toolchest/main"]),
        p.b.apps.head("game").unwrap()
    );
    assert_eq!(
        said(&["status", "--porcelain", "-b"]),
        "## main...toolchest/main"
    );

    let config = std::fs::read_to_string(root.join(".git/config")).unwrap();
    let token = p.b.apps.tokens("game").pop().unwrap();
    assert!(
        !config.contains("credential") && !config.contains(&token),
        "{config}"
    );
    assert!(!config.contains("http."), "{config}");
    // The server's own copy is gone, and its credential isn't in the project.
    let own = p.b.d.data_dir.join("app-toolchest");
    assert_eq!(std::fs::read_dir(own.join("fetch")).unwrap().count(), 0);
    assert_eq!(target_file(&p, &bobs.d).len(), 1);

    // A project with code of its own gets the remote alone.
    let own = p.repository("bob", "own");
    let args = DeployProvisionArgs {
        id: "own".into(),
        folder: own.clone(),
        name: None,
        ..p.args("bob", "own")
    };
    let made = provision::start(&bobs.d, args).await.unwrap();
    assert_eq!(made.outcome, DeployOutcome::Done, "{made:?}");
    let config = std::fs::read_to_string(Path::new(&own).join(".git/config")).unwrap();
    assert!(config.contains("[remote \"toolchest\"]"));
    assert!(!config.contains("credential"), "{config}");
}

#[tokio::test(flavor = "multi_thread")]
async fn giving_up_takes_the_new_folder_away() {
    let Some(p) = People::new().await else {
        return;
    };
    let bob = p.deploy("bob");
    let args = p.args("bob", "game");
    let id = args.id.clone();
    // It fails once the folder is there, at the row.
    fail_saving(
        &bob.scope()
            .unwrap()
            .paths
            .root
            .join(haruspex_core::user_files::USER_DB),
    );
    let failed = provision::start(&bob, args).await.unwrap();
    assert_eq!(
        (failed.outcome, failed.app_made),
        (DeployOutcome::Failed, true)
    );
    let root = Path::new(&p.folder("bob")).join("game");
    assert!(root.is_dir());
    provision::cancel(&bob, &id).await.unwrap();
    assert!(!root.exists());
    assert!(p.b.apps.tokens("game").len() <= 1);
    // The app is there, and theirs.
    assert_eq!(p.owned(), [("game".to_string(), true)]);
}

/// Git runs the program a repository's `core.fsmonitor` names. The user
/// writes that, so it may reach no more than they do.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_program_named_in_a_repository_stays_in_its_users_folders() {
    let Some(p) = People::new().await else {
        return;
    };
    let bobs = p.project("bob", "game").await;
    let ran = p.base.join("bob/ran");
    let outside = p.base.join("eve/outside");
    let data = p.b.d.data_dir.join("outside");
    let hook = p.base.join("bob/hook");
    let script = format!(
        "#!/bin/sh\necho x >> \"{}\"\necho x > \"{}\"\necho x > \"{}\"\nexit 1\n",
        ran.display(),
        outside.display(),
        data.display()
    );
    std::fs::write(&hook, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    let quoted = format!("\"{}\"", hook.display());
    assert!(git(&bobs.root, &["config", "core.fsmonitor", &quoted]).0);

    all_work(&bobs).await;
    // An admin's new token goes to their project as well.
    let anns = p.opened("ann", "game", &p.repository("ann", "game"));
    let url = p.b.apps.git_url("game");
    assert!(git(&anns.root, &["remote", "add", "toolchest", &url]).0);
    assert!(run("deploy_adopt", &anns).await.is_ok());
    assert!(run("deploy_reconnect", &anns).await.is_ok());

    assert!(ran.exists(), "git never ran it");
    assert!(!outside.exists() && !data.exists());
    // Run by the server's own account, it would.
    git(&bobs.root, &["status"]);
    assert!(outside.exists() && data.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_permission_withdrawn_while_an_app_is_made_stops_it() {
    let Some(p) = People::new().await else {
        return;
    };
    let bob = p.deploy("bob");
    p.b.apps.hold_next_job();
    let args = p.args("bob", "game");
    let making = tokio::spawn(async move { provision::start(&bob, args).await.unwrap() });
    until(|| p.b.apps.called("job_status") > 1).await;
    p.permit("bob", false);
    p.b.apps.finish_held();
    let made = making.await.unwrap();
    assert_eq!(made.error.as_deref(), Some(NOT_PERMITTED));
    assert_eq!((made.outcome, made.app_made), (DeployOutcome::Failed, true));
    assert_eq!(p.b.apps.called("app_connect"), 0);
    assert!(!Path::new(&p.folder("bob")).join("game").exists());
    // It is the admins' from here on.
    assert!(p.owners().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_cant_keep_apps_apart_is_too_old_for_others() {
    let Some(p) = People::new().await else {
        return;
    };
    let bobs = p.project("bob", "game").await;
    let state = access::status(&bobs.d).await.unwrap();
    assert_eq!(
        (state.state, state.detail),
        (AppToolchestState::Ready, None)
    );

    p.b.set_toolchest_id(None);
    let state = access::status(&bobs.d).await.unwrap();
    assert_eq!(
        (state.state, state.detail),
        (AppToolchestState::TooOld, None)
    );
    let made = p.make("bob", "more").await;
    assert!(made.error.unwrap().contains("update App Toolchest"));
    assert_eq!(p.b.apps.called("apps_create"), 1);
    // The admins' own apps don't need it.
    p.project("ann", "admins").await;
}

/// Reconnecting gives a new token only to those who may still have one.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_token_reaches_the_owner_and_nobody_who_lost_the_permission() {
    let Some(p) = People::new().await else {
        return;
    };
    let bobs = p.project("bob", "game").await;
    let anns = p.opened("ann", "game", &p.repository("ann", "game"));
    let url = p.b.apps.git_url("game");
    assert!(git(&anns.root, &["remote", "add", "toolchest", &url]).0);
    let old = target_file(&p, &bobs.d);
    run("deploy_adopt", &anns).await.unwrap();
    let new = target_file(&p, &bobs.d);
    assert_ne!(new, old);
    // With no token in their repository, as before.
    let config = std::fs::read_to_string(Path::new(&bobs.root).join(".git/config")).unwrap();
    assert!(!config.contains("credential"), "{config}");
    assert!(
        credentials::remote_url(&bobs.d.place(None).unwrap(), &bobs.root)
            .await
            .is_ok_and(|u| u == Some(url))
    );

    p.permit("bob", false);
    run("deploy_reconnect", &anns).await.unwrap();
    assert_eq!(target_file(&p, &bobs.d), new);
}
