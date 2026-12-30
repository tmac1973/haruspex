//! Deploying a project that is there already, against the mock App Toolchest
//! and the real git.

use std::path::Path;

use haruspex_core::db::types::CodeLocation;
use haruspex_core::tools::deploy::{DeployCaller, DeployHost};

use super::deploy_tests::{git, Bench};
use super::existing::{self, DeployAdoptArgs, DeployFolder, DeployFolderArgs};
use super::provision::{self, DeployOutcome, DeployProvisionArgs};
use super::rules::DeployRules;

/// A folder with one file, that is no repository.
fn folder(b: &Bench, name: &str) -> String {
    let root = b.projects().join(name);
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("index.html"), "<p>hi</p>").unwrap();
    root.to_string_lossy().into_owned()
}

/// A repository with a commit on `branch`.
fn project(b: &Bench, name: &str, branch: &str) -> String {
    let root = folder(b, name);
    assert!(git(&root, &["init", "-q", "-b", branch]).0);
    assert!(git(&root, &["add", "."]).0);
    assert!(git(&root, &["commit", "-q", "-m", "mine"]).0);
    root
}

async fn look(b: &Bench, root: &str) -> DeployFolder {
    let args = DeployFolderArgs {
        folder: root.into(),
        wsl_distro: None,
    };
    existing::look(&b.d, &args).await.unwrap()
}

fn order(b: &Bench, app: &str, root: &str, branch: Option<&str>) -> DeployProvisionArgs {
    DeployProvisionArgs {
        folder: root.into(),
        name: None,
        branch: branch.map(String::from),
        ..b.args(app, app)
    }
}

fn adoption(root: &str, branch: &str) -> DeployAdoptArgs {
    DeployAdoptArgs {
        folder: root.into(),
        wsl_distro: None,
        branch: branch.into(),
    }
}

fn remote(root: &str) -> String {
    let (_, url) = git(root, &["remote", "get-url", "toolchest"]);
    url.trim().to_string()
}

/// What must not change: the commit, the branch, and every file.
fn work(root: &str) -> String {
    let said = |args: &[&str]| git(root, args).1;
    [
        said(&["rev-parse", "HEAD"]),
        said(&["branch", "--show-current"]),
        said(&["status", "--porcelain", "--ignored"]),
        said(&["ls-files", "-s"]),
    ]
    .concat()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_with_history_is_connected_and_nothing_in_it_changes() {
    let b = Bench::new().await;
    let root = project(&b, "mine", "master");
    assert!(git(&root, &["switch", "-qc", "feature"]).0);
    std::fs::write(Path::new(&root).join("dirty.txt"), "x").unwrap();
    let found = look(&b, &root).await;
    assert!(found.repository && found.target.is_none() && found.remote.is_none());
    assert_eq!(found.branch.as_deref(), Some("feature"));
    assert_eq!(found.default_branch.as_deref(), Some("master"));
    assert_eq!(found.branches, ["feature", "master"]);

    let before = work(&root);
    let no = provision::start(&b.d, order(&b, "mine", &root, Some("gone"))).await;
    assert!(no.unwrap_err().contains("no branch 'gone'"));
    assert_eq!(b.apps.called("apps_create"), 0);
    let done = provision::start(&b.d, order(&b, "mine", &root, Some("master"))).await;
    let done = done.unwrap();
    assert_eq!(done.outcome, DeployOutcome::Done, "{done:?}");
    assert_eq!(b.apps.last_args("apps_create")["empty"], true);
    assert_eq!(work(&root), before);
    assert_eq!(b.apps.head("mine"), None, "nothing is pushed");
    assert_eq!(done.target.as_ref().unwrap().branch, "master");
    assert_eq!(look(&b, &root).await.target, done.target);

    // The agent is told to prepare it, until something was pushed.
    let rules = DeployRules::new(b.d.scopes.clone(), b.d.mcp.clone());
    let caller = DeployCaller {
        session_id: "s".into(),
        user_id: None,
        at: Some(CodeLocation {
            wsl_distro: None,
            root: root.clone(),
        }),
    };
    let note = rules.note(&caller).await.unwrap();
    assert!(note.waiting && note.branch == "master");
    let (ok, said) = git(&root, &["push", "-q", "toolchest", "master:main"]);
    assert!(ok, "{said}");
    assert!(!rules.note(&caller).await.unwrap().waiting);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_without_git_gets_an_empty_repository_when_asked() {
    let b = Bench::new().await;
    let root = folder(&b, "plain");
    assert!(!look(&b, &root).await.repository);
    let err = provision::start(&b.d, order(&b, "plain", &root, None)).await;
    assert!(err.unwrap_err().contains("no git repository"));

    let args = DeployFolderArgs {
        folder: root.clone(),
        wsl_distro: None,
    };
    existing::create_repository(&b.d, &args).await.unwrap();
    existing::create_repository(&b.d, &args).await.unwrap();
    let found = look(&b, &root).await;
    assert!(found.repository);
    assert_eq!(found.branch.as_deref(), Some("main"));
    assert!(
        !git(&root, &["rev-parse", "HEAD"]).0,
        "nothing is committed"
    );
    let done = provision::start(&b.d, order(&b, "plain", &root, Some("main"))).await;
    assert_eq!(done.unwrap().outcome, DeployOutcome::Done);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remote_that_goes_elsewhere_stops_it_before_an_app_is_made() {
    let b = Bench::new().await;
    let root = project(&b, "mine", "main");
    for url in [
        "http://else.lan/git/notes.git",
        "git@github.com:me/notes.git",
        &b.apps.git_url("notes").replace("/git/", "/other/"),
    ] {
        git(&root, &["remote", "remove", "toolchest"]);
        assert!(git(&root, &["remote", "add", "toolchest", url]).0);
        assert_eq!(look(&b, &root).await.remote.unwrap().app, None, "{url}");
        let made = provision::start(&b.d, order(&b, "mine", &root, None)).await;
        assert!(made.unwrap_err().contains("goes somewhere else"));
        let taken = existing::adopt(&b.d, &adoption(&root, "main")).await;
        assert!(taken.unwrap_err().contains("goes somewhere else"));
        assert_eq!(remote(&root), url);
    }
    assert_eq!(b.apps.called("apps_create"), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_older_set_ups_remote_is_taken_over_without_its_token() {
    let b = Bench::new().await;
    let first = b.make("notes", "one").await.root.unwrap();
    let clean = b.apps.git_url("notes");
    let with_token = clean.replace("://", "://toolchest:0ld-t0ken-in-url@");
    let root = project(&b, "mine", "main");
    git(&root, &["remote", "add", "toolchest", &with_token]);
    let found = look(&b, &root).await;
    assert_eq!(found.remote.unwrap().app.as_deref(), Some("notes"));
    let before = work(&root);

    // Not this connection's app: nothing changes, here or on the server.
    let connects = b.apps.called("app_connect");
    b.apps.fail_next("app_status");
    let err = existing::adopt(&b.d, &adoption(&root, "main")).await;
    assert!(err.unwrap_err().contains("app_status went wrong"));
    assert_eq!(remote(&root), with_token);
    assert_eq!(b.apps.called("app_connect"), connects);

    let done = existing::adopt(&b.d, &adoption(&root, "main")).await;
    let target = done.unwrap().target.unwrap();
    assert_eq!((target.app.as_str(), &target.git_url), ("notes", &clean));
    assert_eq!(remote(&root), clean);
    assert_eq!(work(&root), before);
    let config = std::fs::read_to_string(Path::new(&root).join(".git/config")).unwrap();
    assert!(!config.contains("0ld-t0ken"), "{config}");
    assert!(!super::credentials::scrub(&with_token).contains("0ld-t0ken"));
    // Both have the app's new token.
    for at in [&root, &first] {
        let (ok, said) = git(at, &["fetch", "-q", "toolchest"]);
        assert!(ok, "{said}");
    }
    assert_eq!(b.apps.tokens("notes").len(), 1);
    let twice = existing::adopt(&b.d, &adoption(&root, "main")).await;
    assert!(twice.unwrap_err().contains("already deploys to notes"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_app_this_connection_may_not_use_is_named_and_left_alone() {
    let b = Bench::new().await;
    let root = project(&b, "mine", "main");
    let url = b.apps.git_url("game");
    git(&root, &["remote", "add", "toolchest", &url]);
    // The mock lists `notes` alone.
    b.apps.fail_next("app_status");
    let err = existing::adopt(&b.d, &adoption(&root, "main")).await;
    let err = err.unwrap_err();
    assert!(
        err.contains("may not use game") && err.contains("Connections"),
        "{err}"
    );
    assert_eq!(remote(&root), url);
    assert_eq!(look(&b, &root).await.target, None);
    assert_eq!(b.apps.called("app_connect"), 0);
}
