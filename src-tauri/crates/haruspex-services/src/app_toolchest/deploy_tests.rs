//! Deploying a project, from making its app to forgetting it, against a mock
//! App Toolchest and the real git over HTTP.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use haruspex_core::db::types::CodeLocation;
use haruspex_core::db::InstanceDb;
use haruspex_core::events::{CoreEvent, DeployStep, EventBus};
use haruspex_core::scope::UserScopes;
use serde_json::json;

use super::mock::{connect, serve, Apps, Mock, Running};
use super::provision::{self, DeployOutcome, DeployProvisionArgs, DeployProvisioned};
use super::targets::{self, Deploy};
use super::test_support::Authority;
use super::{credentials, ENTRY_ID};

pub(super) struct Bench {
    pub dir: tempfile::TempDir,
    pub d: Deploy,
    pub apps: Arc<Apps>,
    pub(super) bus: EventBus,
    pub(super) server: Running,
}

impl Bench {
    pub async fn new() -> Self {
        Self::with(None).await
    }

    /// One whose server has a certificate `authority` signed.
    pub async fn with(authority: Option<&Authority>) -> Self {
        // Spaces, as in "Application Support", and a quote.
        let dir = tempfile::Builder::new()
            .prefix("it's a t")
            .tempdir()
            .unwrap();
        let apps = Apps::new();
        let mock = Mock {
            apps: Some(apps.clone()),
            ..Mock::default()
        };
        let (base, server) = serve(mock, authority).await;
        let ca = authority.map(Authority::pem);
        let mcp = connect(&base, ca.as_deref()).await.unwrap();
        let db = InstanceDb::open(&dir.path().join("test.db")).unwrap();
        let bus = EventBus::default();
        let data_dir = dir.path().join("data dir");
        std::fs::create_dir_all(dir.path().join("projects")).unwrap();
        let d = Deploy {
            scopes: UserScopes::new(Arc::new(db), bus.clone(), data_dir.clone()),
            mcp,
            data_dir,
            user: None,
            folders: Default::default(),
        };
        let bench = Self {
            dir,
            d,
            apps,
            bus,
            server,
        };
        bench.save_connection(&bench.apps, authority, Some("srv-1"));
        bench
    }

    /// Have Settings hold the server of `apps` as the connection.
    pub(super) fn save_connection(
        &self,
        apps: &Apps,
        authority: Option<&Authority>,
        id: Option<&str>,
    ) {
        let url = apps.git_url("x").replace("/git/x.git", "/mcp");
        let mut source = json!({ "kind": "remote", "url": url, "entryId": ENTRY_ID });
        if let Some(authority) = authority {
            source["caPem"] = json!(authority.pem());
        }
        if let Some(id) = id {
            source["toolchestId"] = json!(id);
        }
        let saved = json!({ "integrations": { "mcp": { "servers": [{
            "id": "at", "label": "App Toolchest", "enabled": true, "addonProjects": [],
            "source": source,
            "secrets": {}, "toolEnabled": {}, "proxyUse": "auto", "setupComplete": true
        }] } } });
        haruspex_core::settings::put_section_value(
            self.d.scopes.instance(),
            haruspex_core::settings::SettingsSection::Integrations,
            &saved,
        )
        .unwrap();
    }

    /// Change only the id the connection has for the server.
    pub(super) fn set_toolchest_id(&self, id: Option<&str>) {
        let mut server = json!(self.d.connection().unwrap());
        server["source"]["toolchestId"] = json!(id);
        let all = json!({ "integrations": { "mcp": { "servers": [server] } } });
        haruspex_core::settings::put_section_value(
            self.d.scopes.instance(),
            haruspex_core::settings::SettingsSection::Integrations,
            &all,
        )
        .unwrap();
    }

    /// The same server and apps, at another address.
    pub(super) async fn move_server(&mut self, authority: Option<&Authority>) {
        let mock = Mock {
            apps: Some(self.apps.clone()),
            ..Mock::default()
        };
        let (base, server) = serve(mock, authority).await;
        let ca = authority.map(Authority::pem);
        self.d.mcp = connect(&base, ca.as_deref()).await.unwrap();
        std::mem::replace(&mut self.server, server).stop().await;
        self.save_connection(&self.apps, authority, Some("srv-1"));
    }

    pub(super) fn projects(&self) -> PathBuf {
        let folder = self.dir.path().join("projects").canonicalize().unwrap();
        // Without Windows' `\\?\` prefix, as the app has a folder.
        haruspex_core::file_util::strip_verbatim(&folder)
    }

    pub(super) fn args(&self, app: &str, name: &str) -> DeployProvisionArgs {
        DeployProvisionArgs {
            id: format!("{}-{name}", self.dir.path().display()),
            app: app.into(),
            template: "static".into(),
            folder: self.projects().to_string_lossy().into_owned(),
            wsl_distro: None,
            name: Some(name.into()),
            branch: None,
            open: None,
        }
    }

    pub async fn make(&self, app: &str, name: &str) -> DeployProvisioned {
        provision::start(&self.d, self.args(app, name))
            .await
            .unwrap()
    }

    /// A second project of an app that is there, as phase 06 connects one.
    async fn clone_again(&self, app: &str, name: &str) -> String {
        let first = self.d.scopes.local().db.deploy_targets().unwrap();
        let mut target = first.into_iter().find(|t| t.app == app).unwrap();
        let connection = super::client::AppToolchest::new(&self.d.mcp, "at")
            .app_connect(app, false)
            .await
            .unwrap();
        target.id = format!("second-{name}");
        let place = crate::code::git::Place::Host;
        let access = credentials::save(&place, &self.d.data_dir, &target.id, &connection, None)
            .await
            .unwrap();
        let root = crate::code::git::clone_with_config(
            &place,
            &connection.git_url,
            (&self.projects().to_string_lossy(), name),
            credentials::REMOTE,
            &credentials::settings(&connection.git_url, &access),
            &Default::default(),
        )
        .await
        .unwrap();
        target.repo_dir = targets::repo_dir(&place, &root).await.unwrap().unwrap();
        self.d.scopes.local().db.put_deploy_target(&target).unwrap();
        root
    }

    pub(super) fn session(&self, root: &str) -> String {
        let at = CodeLocation {
            wsl_distro: None,
            root: root.into(),
        };
        let db = self.d.scopes.local().db;
        db.create_code_session_in(&at, None, None, None).unwrap().id
    }

    fn credentials(&self) -> usize {
        std::fs::read_dir(self.d.data_dir.join("app-toolchest/git")).map_or(0, Iterator::count)
    }
}

/// The user's own git, with a helper of their own that knows nothing here.
pub(super) fn git(dir: &str, args: &[&str]) -> (bool, String) {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "")
        .env("SSH_ASKPASS", "")
        .output()
        .unwrap();
    let text = [out.stdout, out.stderr].concat();
    (out.status.success(), String::from_utf8_lossy(&text).into())
}

/// Give the repository a name to commit with. This computer's git may have none,
/// and Haruspex's own commits don't go through `git` above.
pub(super) fn name_in(root: &str) {
    assert!(git(root, &["config", "user.name", "t"]).0);
    assert!(git(root, &["config", "user.email", "t@example.com"]).0);
}

pub(super) fn commit_and_push(root: &str, file: &str) -> (bool, String) {
    std::fs::write(Path::new(root).join(file), "x").unwrap();
    assert!(git(root, &["add", "."]).0);
    assert!(git(root, &["commit", "-q", "-m", file]).0);
    git(root, &["pull", "-q", "--rebase", "toolchest", "main"]);
    git(root, &["push", "-q", "toolchest", "HEAD:main"])
}

/// Everything in `.git` that is text, for looking for a token.
fn config(root: &str) -> String {
    let read = |f: &str| std::fs::read_to_string(Path::new(root).join(".git").join(f));
    format!("{}{:?}", read("config").unwrap(), read("logs/HEAD"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_project_is_cloned_and_pushes_with_no_token_in_sight() {
    let b = Bench::new().await;
    let mut events = b.bus.subscribe();
    let made = b.make("game", "my game").await;
    assert_eq!(made.outcome, DeployOutcome::Done, "{made:?}");
    let root = made.root.clone().unwrap();
    assert!(root.ends_with("my game") && Path::new(&root).join("AGENTS.md").is_file());

    let (ok, said) = commit_and_push(&root, "a.txt");
    assert!(ok, "{said}");
    assert!(git(&root, &["fetch", "toolchest"]).0);

    let token = b.apps.tokens("game").pop().unwrap();
    let mut told = format!(
        "{made:?}{}{}",
        config(&root),
        git(&root, &["remote", "-v"]).1
    );
    let mut steps = Vec::new();
    while let Some(event) = events.try_recv() {
        told.push_str(&serde_json::to_string(&event.event).unwrap());
        if let CoreEvent::DeployProgress { step, .. } = event.event {
            if steps.last() != Some(&step) {
                steps.push(step);
            }
        }
    }
    assert!(!told.contains(&token), "{told}");
    use DeployStep::{Connect, Create, Repository, Save, Wait};
    assert_eq!(steps, [Create, Wait, Connect, Repository, Save]);
    // Whatever prints it, the token is blanked out.
    assert!(!credentials::scrub(&format!("password={token}")).contains(&token));

    let target = made.target.unwrap();
    assert_eq!(
        (target.app.as_str(), target.branch.as_str()),
        ("game", "main")
    );
    assert_eq!(target.git_url, b.apps.git_url("game"));
    assert_eq!(target.live_url.as_deref(), Some("http://game.localhost"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let file = b.d.data_dir.join("app-toolchest/git").join(&target.id);
        let mode = file.metadata().unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worktrees_share_their_repositorys_target_and_another_folder_has_none() {
    let b = Bench::new().await;
    let made = b.make("game", "game").await;
    let root = made.root.unwrap();
    let tree = b.projects().join("tree").to_string_lossy().into_owned();
    assert!(git(&root, &["worktree", "add", "-q", &tree]).0);
    let sub = Path::new(&tree).join("sub");
    std::fs::create_dir(&sub).unwrap();
    for at in [root.as_str(), tree.as_str(), sub.to_str().unwrap()] {
        let found = targets::get(&b.d, &b.session(at)).await.unwrap();
        assert_eq!(found, made.target, "{at}");
    }
    let outside = b.session(b.projects().to_str().unwrap());
    assert_eq!(targets::get(&b.d, &outside).await.unwrap(), None);
    assert!(targets::get(&b.d, "nobody's").await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn other_remotes_on_the_same_server_keep_the_users_helpers() {
    let b = Bench::new().await;
    let root = b.make("game", "game").await.root.unwrap();
    b.make("other", "other").await;
    let ask = |url: &str| {
        let url = url.to_string();
        let args = ["config", "--local", "--get-urlmatch", "credential", &url];
        git(&root, &args).1
    };
    assert!(ask(&b.apps.git_url("game")).contains("store --file="));
    assert_eq!(ask(&b.apps.git_url("other")), "");
    // And git itself: its own app is reached, the other one is not.
    assert!(git(&root, &["ls-remote", &b.apps.git_url("game")]).0);
    assert!(!git(&root, &["ls-remote", &b.apps.git_url("other")]).0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_failed_step_is_gone_on_with_and_nothing_is_made_twice() {
    let b = Bench::new().await;
    for (n, (tool, step)) in [
        ("apps_create", DeployStep::Create),
        ("job_status", DeployStep::Create),
        ("app_connect", DeployStep::Connect),
    ]
    .into_iter()
    .enumerate()
    {
        let (app, name) = (format!("app{n}"), format!("p{n}"));
        b.apps.fail_next(tool);
        let failed = b.make(&app, &name).await;
        assert_eq!(failed.outcome, DeployOutcome::Failed, "{tool}");
        assert_eq!(failed.step, Some(step), "{tool}");
        assert!(failed.error.unwrap().contains("went wrong"));
        assert_eq!(failed.app_made, step == DeployStep::Connect);
        assert!(!b.projects().join(&name).exists());
        if tool == "job_status" {
            // The server had made it all the same: the name says so.
            continue;
        }
        let id = b.args(&app, &name).id;
        let done = provision::retry(&b.d, &id).await.unwrap();
        assert_eq!(done.outcome, DeployOutcome::Done, "{done:?}");
        assert!(provision::retry(&b.d, &id).await.is_err(), "it is over");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_creation_the_server_gave_up_starts_over() {
    let b = Bench::new().await;
    b.apps.fail_next_job();
    let failed = b.make("game", "game").await;
    assert_eq!(failed.error.as_deref(), Some("The build failed."));
    assert_eq!(
        (failed.step, failed.app_made),
        (Some(DeployStep::Create), false)
    );
    let done = provision::retry(&b.d, &b.args("game", "game").id)
        .await
        .unwrap();
    assert_eq!(done.outcome, DeployOutcome::Done);
    assert_eq!(b.apps.called("apps_create"), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connection_lost_while_waiting_goes_on_with_the_same_job() {
    let b = Bench::new().await;
    b.apps
        .drop_poll
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let failed = b.make("game", "game").await;
    assert_eq!(failed.outcome, DeployOutcome::Failed);
    assert_eq!(failed.step, Some(DeployStep::Wait), "{failed:?}");
    assert_eq!(
        failed.error.as_deref(),
        Some("App Toolchest doesn't answer. Check that it is running.")
    );
    let done = provision::retry(&b.d, &b.args("game", "game").id)
        .await
        .unwrap();
    assert_eq!(done.outcome, DeployOutcome::Done, "{done:?}");
    assert_eq!(b.apps.called("apps_create"), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_clone_leaves_no_folder_and_no_credential() {
    let b = Bench::new().await;
    // Taken between the check and the clone: by an app of the user's, say.
    let taken = b.projects().join("game");
    b.apps.hold_next_job();
    let (d, args) = (b.d.clone(), b.args("game", "game"));
    let id = args.id.clone();
    let running = tokio::spawn(async move { provision::start(&d, args).await });
    for _ in 0..500 {
        if b.apps.called("job_status") > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    // Under way: a second start or retry is refused.
    assert!(provision::retry(&b.d, &id).await.is_err());
    assert!(provision::start(&b.d, b.args("game", "game"))
        .await
        .is_err());
    provision::cancel(&b.d, &id).await.unwrap();
    let stopped = running.await.unwrap().unwrap();
    assert_eq!(stopped.outcome, DeployOutcome::Cancelled);
    assert_eq!(
        (stopped.step, stopped.app_made),
        (Some(DeployStep::Create), false)
    );
    assert_eq!(b.apps.called("job_cancel"), 1);
    assert!(!b.apps.repo("game").exists());

    std::fs::create_dir(&taken).unwrap();
    std::fs::write(taken.join("mine.txt"), "x").unwrap();
    let failed = provision::retry(&b.d, &id).await.unwrap();
    assert_eq!(failed.step, Some(DeployStep::Repository));
    assert!(failed.app_made && failed.error.unwrap().contains("already in your projects"));
    assert!(taken.join("mine.txt").is_file());
    assert_eq!(b.credentials(), 0);

    // Given up: nobody has its token, so it is revoked.
    let before = b.apps.tokens("game");
    provision::cancel(&b.d, &id).await.unwrap();
    assert_ne!(b.apps.tokens("game"), before);
    assert!(provision::retry(&b.d, &id).await.is_err());
}

/// Make saving the project's app fail.
pub(super) fn fail_saving(db: &Path) {
    rusqlite::Connection::open(db)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER no BEFORE INSERT ON deploy_targets
             BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn giving_up_after_the_clone_leaves_no_folder_and_no_credential() {
    let b = Bench::new().await;
    fail_saving(&b.dir.path().join("test.db"));
    for (name, worked_in) in [("game", false), ("tool", true)] {
        let failed = b.make(name, name).await;
        assert_eq!(failed.step, Some(DeployStep::Save), "{failed:?}");
        let root = b.projects().join(name);
        assert!(root.join(".git").exists());
        if worked_in {
            std::fs::write(root.join("mine.txt"), "x").unwrap();
        }
        let id = b.args(name, name).id;
        provision::cancel(&b.d, &id).await.unwrap();
        // Only what nobody has worked in goes.
        assert_eq!(root.exists(), worked_in);
        assert_eq!(b.credentials(), 0);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn giving_up_on_a_project_that_is_there_only_takes_the_remote_away() {
    let b = Bench::new().await;
    fail_saving(&b.dir.path().join("test.db"));
    let root = b.projects().join("mine");
    std::fs::create_dir(&root).unwrap();
    let dir = root.to_str().unwrap();
    assert!(git(dir, &["init", "-q", "-b", "main"]).0);
    std::fs::write(root.join("mine.txt"), "x").unwrap();
    let before = config(dir);
    let mut args = b.args("game", "x");
    (args.folder, args.name) = (dir.into(), None);
    let id = args.id.clone();
    let failed = provision::start(&b.d, args).await.unwrap();
    assert_eq!(failed.step, Some(DeployStep::Save), "{failed:?}");
    provision::cancel(&b.d, &id).await.unwrap();
    assert!(root.join("mine.txt").is_file());
    assert_eq!((config(dir), b.credentials()), (before, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_servers_templates_are_listed_and_one_with_no_title_has_its_id() {
    let b = Bench::new().await;
    let list = provision::templates(&b.d).await.unwrap();
    let list: Vec<_> = list.iter().map(|t| (&*t.id, &*t.title)).collect();
    assert_eq!(list, [("static", "Static"), ("next", "next")]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_taken_folder_is_refused_before_anything_is_made() {
    let b = Bench::new().await;
    std::fs::create_dir(b.projects().join("game")).unwrap();
    let err = provision::start(&b.d, b.args("game", "game")).await;
    assert!(err.unwrap_err().contains("already in your projects folder"));
    assert_eq!(b.apps.called("apps_create"), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_that_is_there_gets_the_app_as_a_remote() {
    let b = Bench::new().await;
    let root = b.projects().join("mine").to_string_lossy().into_owned();
    std::fs::create_dir(&root).unwrap();
    let mut args = b.args("mine", "x");
    (args.folder, args.name) = (root.clone(), None);
    let err = provision::start(&b.d, args.clone()).await.unwrap_err();
    assert!(err.contains("no git repository"), "{err}");

    git(&root, &["init", "-q", "-b", "trunk"]);
    git(
        &root,
        &["remote", "add", "origin", "https://example.com/me/mine.git"],
    );
    let done = provision::start(&b.d, args.clone()).await.unwrap();
    assert_eq!(done.outcome, DeployOutcome::Done, "{done:?}");
    assert_eq!(done.root.as_deref(), Some(root.as_str()));
    assert_eq!(done.target.unwrap().branch, "trunk");
    let (ok, said) = commit_and_push(&root, "a.txt");
    assert!(ok, "{said}");
    assert!(git(&root, &["remote", "-v"])
        .1
        .contains("example.com/me/mine.git"));

    let err = provision::start(&b.d, args).await.unwrap_err();
    assert!(err.contains("already deploys to mine"), "{err}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remote_of_the_same_name_that_goes_elsewhere_stays() {
    let b = Bench::new().await;
    let place = crate::code::git::Place::Host;
    let root = b.projects().join("mine").to_string_lossy().into_owned();
    std::fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q"]);
    let url = "http://hub.lan/git/mine.git";
    let remote = || git(&root, &["remote", "get-url", "toolchest"]).1;

    git(
        &root,
        &["remote", "add", "toolchest", "http://else.lan/x.git"],
    );
    let err = credentials::set_remote(&place, &root, url, None).await;
    assert!(err.unwrap_err().contains("goes somewhere else"));
    credentials::remove_remote(&place, &root, url)
        .await
        .unwrap();
    assert_eq!(remote().trim(), "http://else.lan/x.git");

    // One that an older set-up made, with the token in it, is cleaned.
    let old = "http://toolchest:t0ken-in-url@hub.lan/git/mine.git";
    git(&root, &["remote", "set-url", "toolchest", old]);
    credentials::set_remote(&place, &root, url, None)
        .await
        .unwrap();
    assert_eq!(remote().trim(), url);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reconnecting_one_project_keeps_the_apps_other_projects_working() {
    let b = Bench::new().await;
    let first = b.make("game", "one").await.root.unwrap();
    let second = b.clone_again("game", "two").await;
    let session = b.session(&first);
    // Revoked on the server: neither can push.
    b.apps.revoke_all("game");
    assert!(!commit_and_push(&first, "a").0);

    let changed = targets::reconnect(&b.d, &session).await.unwrap();
    assert_eq!(changed.notice, None);
    assert_eq!(b.apps.tokens("game").len(), 1);
    for root in [&first, &second] {
        let (ok, said) = commit_and_push(root, "b");
        assert!(ok, "{root}: {said}");
    }
    // Set up again, not twice.
    assert_eq!(config(&first).matches("helper = ").count(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn forgetting_a_project_revokes_only_when_no_other_uses_the_app() {
    let b = Bench::new().await;
    let first = b.make("game", "one").await.root.unwrap();
    let second = b.clone_again("game", "two").await;
    let before = b.apps.tokens("game");

    let gone = targets::forget(&b.d, &b.session(&first)).await.unwrap();
    assert_eq!((gone.target, gone.notice), (None, None));
    assert_eq!(b.apps.tokens("game"), before);
    assert!(
        Path::new(&first).join("AGENTS.md").is_file(),
        "the code stays"
    );
    assert_eq!(git(&first, &["remote"]).1, "");
    assert!(!config(&first).contains("credential"));
    assert_eq!(b.credentials(), 1);
    assert_eq!(targets::get(&b.d, &b.session(&first)).await.unwrap(), None);
    let (ok, said) = commit_and_push(&second, "b");
    assert!(ok, "{said}");

    // The last one, with the server unable to help: said, and forgotten.
    b.apps.fail_next("app_connect");
    let gone = targets::forget(&b.d, &b.session(&second)).await.unwrap();
    assert!(gone.notice.unwrap().contains("stays valid"));
    assert_eq!(b.credentials(), 0);
    assert!(targets::forget(&b.d, &b.session(&second)).await.is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saved_tokens_are_hidden_again_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let git = dir.path().join("app-toolchest/git");
    std::fs::create_dir_all(&git).unwrap();
    std::fs::write(
        git.join("a"),
        "http://toolchest:tok%2Dfrom%2Dbefore@h%3a80\n",
    )
    .unwrap();
    credentials::hide_saved(dir.path(), &[]).await;
    assert_eq!(
        credentials::scrub("it is tok-from-before"),
        "it is [redacted]"
    );
}

/// The scripts a WSL project's credential is written and deleted with, run
/// by this computer's own shell.
#[cfg(unix)]
#[test]
fn the_wsl_scripts_write_a_private_file_under_the_home_and_delete_it() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::Builder::new().prefix("a home").tempdir().unwrap();
    let run = |script: &str, name: &str| {
        let mut child = Command::new("sh")
            .args(["-c", script, "sh", credentials::WSL_DIR, name])
            .env("HOME", home.path())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let _ = child.stdin.take().unwrap().write_all(b"http://u:t@h\n");
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    let path = run(credentials::WSL_SAVE, "id-1");
    let certificate = run(credentials::WSL_SAVE, "id-1.pem");
    let file = home.path().join(credentials::WSL_DIR).join("id-1");
    assert_eq!(Path::new(&path), file);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "http://u:t@h\n");
    assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    run(credentials::WSL_REMOVE, "id-1");
    assert!(!file.exists() && !Path::new(&certificate).exists());
}
