//! Pushing a project for its user: real git against the mock App Toolchest,
//! on the desktop and as a server user whose git is in the real sandbox.
//! Where this computer has no sandbox, that half is skipped.

use std::path::Path;
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use haruspex_core::tools::deploy::DEPLOY_PUSH;
use haruspex_core::tools::native::deploy_push::DeployPushTool;
use haruspex_core::tools::{ToolOutput, ToolRegistry};
use serde_json::{json, Value};

use super::access_tests::{People, Project};
use super::deploy_tests::{git, name_in, Bench};
use super::mock::Apps;
use super::provision::{self, DeployOutcome, DeployProvisionArgs};
use super::rules::DeployRules;
use super::rules_tests::{context, Asked};
use super::upload::{self, DeployPushArgs, DeployPushOutcome, DeployPushed};

use DeployPushOutcome::{Ask, Done, Failed};

/// One project that has the app `game`, and what keeps it there.
struct One {
    _desk: Option<Bench>,
    people: Option<People>,
    apps: Arc<Apps>,
    p: Project,
}

/// The same project on the desktop and as a server user's.
async fn both() -> Vec<One> {
    let desk = Bench::new().await;
    let root = desk.make("game", "game").await.root.unwrap();
    name_in(&root);
    let mut all = vec![One {
        apps: desk.apps.clone(),
        p: Project {
            session: desk.session(&root),
            d: desk.d.clone(),
            root,
            app: "game".into(),
        },
        _desk: Some(desk),
        people: None,
    }];
    all.extend(held().await);
    all
}

async fn held() -> Option<One> {
    let people = People::new().await?;
    let p = people.project("bob", "game").await;
    Some(One {
        apps: people.b.apps.clone(),
        p,
        people: Some(people),
        _desk: None,
    })
}

impl One {
    fn write(&self, file: &str, text: &str) {
        let path = Path::new(&self.p.root).join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    async fn ask(&self, args: DeployPushArgs) -> Result<DeployPushed, String> {
        let done = upload::push(&self.p.d, args).await;
        for token in self.apps.tokens("game") {
            assert!(!format!("{done:?}").contains(&token), "{done:?}");
        }
        done
    }

    fn args(&self, message: &str) -> DeployPushArgs {
        DeployPushArgs {
            session_id: self.p.session.clone(),
            message: Some(message.into()),
            files: None,
            agreed: None,
        }
    }

    async fn push(&self, message: &str) -> Result<DeployPushed, String> {
        self.ask(self.args(message)).await
    }

    fn head(&self) -> String {
        self.apps.head("game").unwrap()
    }

    /// The project's own commit.
    fn ours(&self) -> String {
        git(&self.p.root, &["rev-parse", "HEAD"]).1.trim().into()
    }

    /// What git says of the app's repository.
    fn there(&self, args: &[&str]) -> String {
        git(self.apps.repo("game").to_str().unwrap(), args).1
    }

    fn files(&self) -> Vec<String> {
        let listed = self.there(&["ls-tree", "-r", "--name-only", "main"]);
        listed.lines().map(str::to_string).collect()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn changes_are_committed_and_reach_the_app() {
    for one in both().await {
        one.write("a.txt", "a");
        one.write("sub/b ü.txt", "b");
        one.write(".gitignore", "out/\n");
        one.write("out/c.txt", "c");
        std::fs::remove_file(Path::new(&one.p.root).join("AGENTS.md")).unwrap();
        let seen = upload::changes(&one.p.d, &one.p.session).await.unwrap();
        let mut seen: Vec<_> = seen.files.into_iter().map(|f| f.path).collect();
        seen.sort();
        assert_eq!(seen, [".gitignore", "AGENTS.md", "a.txt", "sub/b ü.txt"]);

        let done = one.push("Add a and b").await.unwrap();
        assert_eq!((done.outcome, done.new), (Done, true), "{done:?}");
        assert_eq!(done.commit.id, one.head());
        assert_eq!(done.commit.id, one.ours());
        assert_eq!(done.commit.subject.as_deref(), Some("Add a and b"));
        let listed = one.there(&[
            "-c",
            "core.quotePath=false",
            "ls-tree",
            "-r",
            "--name-only",
            "main",
        ]);
        assert_eq!(listed, ".gitignore\na.txt\nsub/b ü.txt\n");

        // Nothing to commit: the commits that are there, then none.
        one.write("d.txt", "d");
        assert!(git(&one.p.root, &["add", "."]).0);
        assert!(git(&one.p.root, &["commit", "-qm", "by hand"]).0);
        let done = one.push("unused").await.unwrap();
        assert_eq!(done.commit.subject.as_deref(), Some("by hand"));
        assert_eq!(done.commit.id, one.head());
        let again = one.push("unused").await.unwrap();
        assert_eq!((again.outcome, again.new), (Done, false));

        // A message is needed only for something new.
        one.write("e.txt", "e");
        assert!(one.push(" ").await.unwrap_err().contains("commit message"));
        assert_eq!(one.ours(), done.commit.id);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_chosen_files_are_committed() {
    // Names git would take for a pattern. Windows allows no `:` or `*`.
    let pattern = match cfg!(windows) {
        true => "[ab].txt",
        false => ":(glob)*",
    };
    for one in both().await {
        for file in ["a.txt", "b.txt", pattern, "-c"] {
            one.write(file, file);
        }
        assert!(git(&one.p.root, &["add", "b.txt"]).0);
        let choose = |files: &[&str]| DeployPushArgs {
            files: Some(files.iter().map(|f| f.to_string()).collect()),
            ..one.args("Some")
        };
        one.ask(choose(&["a.txt", pattern, "-c"])).await.unwrap();
        let mut committed = ["-c", pattern, "AGENTS.md", "a.txt"];
        committed.sort_unstable();
        assert_eq!(one.files(), committed);
        let status = git(&one.p.root, &["status", "--short"]).1;
        assert_eq!(status, "A  b.txt\n");

        let before = one.ours();
        for wrong in [
            &["a.txt"][..],
            &["none.txt"],
            &["b.txt", "none.txt"],
            &["../x"],
        ] {
            assert!(one.ask(choose(wrong)).await.is_err(), "{wrong:?}");
        }
        assert_eq!((one.ours(), one.head()), (before.clone(), before));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn secrets_and_huge_files_are_refused_by_name() {
    for one in both().await {
        let before = one.ours();
        one.write("ok.txt", "ok");
        one.write("web/.env.local", "KEY=1");
        one.write(
            "deploy/server.txt",
            "-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n",
        );
        one.write(".env.example", "KEY=");
        let big = std::fs::File::create(Path::new(&one.p.root).join("big.bin")).unwrap();
        big.set_len(50_000_001).unwrap();
        let why = one.push("All").await.unwrap_err();
        for file in ["web/.env.local", "deploy/server.txt", "big.bin"] {
            assert!(why.contains(file), "{why}");
        }
        assert!(!why.contains("ok.txt") && !why.contains("example"), "{why}");
        assert_eq!((one.ours(), one.head()), (before.clone(), before));
        assert!(!git(&one.p.root, &["status", "--short"]).1.contains("A "));

        let seen = upload::changes(&one.p.d, &one.p.session).await.unwrap();
        let refused = seen.files.iter().filter(|f| f.refused.is_some()).count();
        assert_eq!((refused, seen.files.len()), (3, 5));

        let args = DeployPushArgs {
            files: Some(vec!["ok.txt".into(), ".env.example".into()]),
            ..one.args("Fine")
        };
        one.ask(args).await.unwrap();
        assert_eq!(one.files(), [".env.example", "AGENTS.md", "ok.txt"]);
        // Taking one out again is no secret.
        assert!(git(&one.p.root, &["add", "web/.env.local"]).0);
        assert!(git(&one.p.root, &["commit", "-qm", "oops"]).0);
        std::fs::remove_file(Path::new(&one.p.root).join("web/.env.local")).unwrap();
        let args = DeployPushArgs {
            files: Some(vec!["web".into()]),
            ..one.args("Take it out")
        };
        one.ask(args).await.unwrap();
        assert_eq!(one.files(), [".env.example", "AGENTS.md", "ok.txt"]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_repository_on_master_makes_its_first_commit() {
    for one in both().await {
        let root = Path::new(&one.p.root).parent().unwrap().join("fresh");
        std::fs::create_dir(&root).unwrap();
        let root = root.to_str().unwrap().to_string();
        assert!(git(&root, &["init", "-q", "-b", "master"]).0);
        let args = DeployProvisionArgs {
            id: format!("{root}-new"),
            app: "fresh".into(),
            template: "static".into(),
            folder: root.clone(),
            wsl_distro: None,
            name: None,
            branch: Some("master".into()),
            open: None,
        };
        let made = provision::start(&one.p.d, args).await.unwrap();
        assert_eq!(made.outcome, DeployOutcome::Done, "{made:?}");
        let session = match (&one.people, &one._desk) {
            (Some(people), _) => people.opened("bob", "fresh", &root).session,
            (_, Some(desk)) => {
                name_in(&root);
                desk.session(&root)
            }
            _ => unreachable!(),
        };
        let args = DeployPushArgs {
            session_id: session,
            ..one.args("First")
        };
        let why = one.ask(args.clone()).await.unwrap_err();
        assert!(why.contains("no commit on master"), "{why}");
        std::fs::write(Path::new(&root).join("index.html"), "hi").unwrap();
        let done = one.ask(args).await.unwrap();
        assert_eq!((done.outcome, done.new), (Done, true));
        assert_eq!(one.apps.head("fresh"), Some(done.commit.id));
        assert_eq!(git(&root, &["branch", "--show-current"]).1, "master\n");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worktree_on_another_branch_pushes_only_what_was_merged() {
    for one in both().await {
        let tree = Path::new(&one.p.root).parent().unwrap().join("tree");
        let tree = tree.to_str().unwrap().to_string();
        let add = ["worktree", "add", "-q", "-b", "feature", &tree];
        assert!(git(&one.p.root, &add).0);
        let session = match (&one.people, &one._desk) {
            (Some(people), _) => people.opened("bob", "game", &tree).session,
            (_, Some(desk)) => desk.session(&tree),
            _ => unreachable!(),
        };
        std::fs::write(Path::new(&tree).join("f.txt"), "f").unwrap();
        let args = DeployPushArgs {
            session_id: session.clone(),
            ..one.args("Feature")
        };
        let blocked = upload::changes(&one.p.d, &session).await.unwrap().blocked;
        assert!(blocked.unwrap().contains("branch feature"));
        let why = one.ask(args.clone()).await.unwrap_err();
        assert!(why.contains("only main deploys"), "{why}");

        assert!(git(&tree, &["add", "."]).0);
        assert!(git(&tree, &["commit", "-qm", "f"]).0);
        assert!(!one.ask(args.clone()).await.unwrap().new);
        assert!(git(&one.p.root, &["merge", "-q", "feature"]).0);
        assert!(one.ask(args).await.unwrap().new);
        assert_eq!(one.files(), ["AGENTS.md", "f.txt"]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_app_with_commits_of_its_own_is_never_pushed_over() {
    for one in both().await {
        let bare = one.apps.repo("game");
        let bare = bare.to_str().unwrap();
        let other = tempfile::tempdir().unwrap();
        let at = other.path().to_str().unwrap();
        assert!(git(at, &["clone", "-q", bare, "."]).0);
        assert!(git(at, &["commit", "-q", "--allow-empty", "-m", "theirs"]).0);
        assert!(git(at, &["push", "-q", "origin", "HEAD:main"]).0);
        let (theirs, ours) = (one.head(), one.ours());
        one.write("a.txt", "a");
        let why = one.push("Mine").await.unwrap_err();
        assert!(
            why.contains("commits on main that this project doesn't"),
            "{why}"
        );
        assert_eq!((one.head(), one.ours()), (theirs, ours));
        assert_eq!(git(&one.p.root, &["status", "--short"]).1, "?? a.txt\n");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sync_that_fails_says_why() {
    for one in both().await {
        let token = one.apps.tokens("game").pop().unwrap();
        let job = json!({"error": "npm ci failed", "logTail": format!("ERR {token}")});
        *one.apps.sync.lock().unwrap() = Some(("failed", job));
        one.write("a.txt", "a");
        let done = one.push("Break it").await.unwrap();
        assert_eq!((done.outcome, done.new), (Failed, true));
        assert_eq!(done.commit.id, one.head());
        assert_eq!(done.error.as_deref(), Some("npm ci failed"));
        assert!(done.log_tail.unwrap().starts_with("ERR "));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_push_that_may_change_live_data_is_asked_about_first() {
    for one in both().await {
        let before = one.head();
        *one.apps.live.lock().unwrap() = Some(before.clone());
        one.write("a.txt", "a");
        assert_eq!(one.push("Harmless").await.unwrap().outcome, Done);

        let before = one.head();
        one.write("pb_migrations/1.js", "1");
        let asked = one.push("A table").await.unwrap();
        assert_eq!(asked.outcome, Ask);
        assert!(asked.question.unwrap().contains("pb_migrations"));
        assert_eq!(one.head(), before);

        // The yes is to that commit, not to one that came after it.
        let yes = DeployPushArgs {
            agreed: Some(asked.commit.id.clone()),
            ..one.args("")
        };
        one.write("b.txt", "b");
        assert!(git(&one.p.root, &["add", "."]).0);
        assert!(git(&one.p.root, &["commit", "-qm", "later"]).0);
        let again = one.ask(yes).await.unwrap();
        assert_eq!((again.outcome, one.head()), (Ask, before));
        let yes = DeployPushArgs {
            agreed: Some(again.commit.id),
            ..one.args("")
        };
        assert_eq!(one.ask(yes).await.unwrap().outcome, Done);
        assert_eq!(one.head(), one.ours());
    }
}

/// `deploy_push` as the agent of `who` calls it in `folder`.
async fn agent(
    people: &People,
    who: &str,
    asked: Arc<Asked>,
    folder: &str,
    args: Value,
) -> ToolOutput {
    let mut tools = ToolRegistry::new();
    tools.register_native(Arc::new(DeployPushTool));
    tools.set_deploy_host(Arc::new(DeployRules::new(people.b.d.clone())));
    let bus = people.b.bus.for_user(Some(&people.id(who)));
    let ctx = context(&people.b, bus, asked, folder);
    tools.execute(DEPLOY_PUSH, args, &ctx).await
}

#[tokio::test(flavor = "multi_thread")]
async fn the_agent_pushes_its_users_project_and_asks_when_it_must() {
    let Some(one) = held().await else { return };
    let people = one.people.as_ref().unwrap();
    let no = || Arc::new(Asked::default());
    one.write("web/a.txt", "a");
    one.write("b.txt", "b");
    // Paths are from the session's folder.
    let web = format!("{}/web", one.p.root);
    let args = json!({ "message": "Add a", "files": ["a.txt"] });
    let out = agent(people, "bob", no(), &web, args.clone()).await;
    assert!(
        !out.is_error && out.content.contains("The preview runs it"),
        "{}",
        out.content
    );
    assert_eq!(one.files(), ["AGENTS.md", "web/a.txt"]);
    for (who, folder) in [("eve", &one.p.root), ("kim", &one.p.root)] {
        let out = agent(people, who, no(), folder, args.clone()).await;
        assert!(out.is_error, "{who}: {}", out.content);
    }

    let before = one.head();
    *one.apps.live.lock().unwrap() = Some(before.clone());
    one.write("pb_hooks/x.js", "x");
    let args = json!({ "message": "A hook" });
    let away = Asked {
        away: true,
        ..Asked::default()
    };
    for who in [Arc::new(away), no()] {
        let out = agent(people, "bob", who, &one.p.root, args.clone()).await;
        assert!(
            out.is_error && out.content.contains("nothing was pushed"),
            "{}",
            out.content
        );
        assert_eq!(one.head(), before);
    }
    let yes = Arc::new(Asked {
        yes: true,
        ..Asked::default()
    });
    let out = agent(people, "bob", yes.clone(), &one.p.root, args).await;
    assert!(!out.is_error, "{}", out.content);
    assert_eq!(one.head(), one.ours());
    let payloads = yes.payloads.lock().unwrap();
    assert_eq!(payloads.len(), 1);
    assert_eq!(payloads[0]["alwaysAsk"], true);
    assert_eq!(payloads[0]["push"], true);
}

/// Looks at every process's arguments until it is told to stop; whether one
/// had `token` in it.
#[cfg(target_os = "linux")]
fn watch_arguments(token: String, stop: Arc<AtomicBool>) -> std::thread::JoinHandle<bool> {
    std::thread::spawn(move || {
        let mut seen = false;
        while !stop.load(Ordering::SeqCst) {
            for process in std::fs::read_dir("/proc").unwrap().flatten() {
                let args = std::fs::read(process.path().join("cmdline")).unwrap_or_default();
                seen |= String::from_utf8_lossy(&args).contains(&token);
            }
        }
        seen
    })
}

/// A program in `dir` that notes each time it is run, and where.
#[cfg(unix)]
fn spy_in(dir: &Path) -> (String, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let (spy, ran) = (dir.join("spy"), dir.join("ran"));
    let script = format!("#!/bin/sh\necho \"$0 $*\" >> \"{}\"\n", ran.display());
    std::fs::write(&spy, script).unwrap();
    std::fs::set_permissions(&spy, std::fs::Permissions::from_mode(0o755)).unwrap();
    (spy.to_str().unwrap().into(), ran)
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn nothing_a_repository_names_is_run_or_reached() {
    let Some(one) = held().await else { return };
    let base = one.people.as_ref().unwrap().base.join("bob");
    let (spy, ran) = spy_in(&base);
    let spy = spy.as_str();
    // Git hands the ones it is told of in a setting to a shell.
    let quoted = format!("\"{spy}\"");
    let quoted = quoted.as_str();
    for hook in [
        "pre-commit",
        "commit-msg",
        "post-commit",
        "post-index-change",
        "reference-transaction",
        "pre-push",
    ] {
        std::os::unix::fs::symlink(spy, Path::new(&one.p.root).join(".git/hooks").join(hook))
            .unwrap();
    }
    let elsewhere = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    elsewhere.set_nonblocking(true).unwrap();
    let there = format!("http://{}/", elsewhere.local_addr().unwrap());
    let url = one.apps.git_url("game");
    let instead = format!("url.{there}.insteadOf");
    let helper = format!("credential.{url}.helper");
    let spied = format!("!{quoted}");
    for (key, value) in [
        ("core.fsmonitor", quoted),
        ("core.sshCommand", quoted),
        ("core.editor", quoted),
        ("core.pager", quoted),
        ("diff.external", quoted),
        ("gpg.format", "openpgp"),
        ("gpg.program", spy),
        ("commit.gpgSign", "true"),
        ("hook.spy.command", quoted),
        ("hook.spy.event", "pre-commit"),
        ("credential.helper", &spied),
        (&helper, &spied),
        (&instead, &url),
        ("http.proxy", &there),
        ("protocol.ext.allow", "always"),
        ("remote.toolchest.url", &there),
        ("remote.toolchest.pushurl", &format!("ext::{spy}")),
        ("remote.toolchest.promisor", "true"),
    ] {
        assert!(git(&one.p.root, &["config", key, value]).0, "{key}");
    }
    one.write("a.txt", "a");

    let stop = Arc::new(AtomicBool::new(false));
    let token = one.apps.tokens("game").pop().unwrap();
    let watching = watch_arguments(token.clone(), stop.clone());
    let done = one.push("Safe").await;
    stop.store(true, Ordering::SeqCst);
    assert!(
        !watching.join().unwrap(),
        "the token was in a process's arguments"
    );
    let done = done.unwrap();
    assert_eq!((done.outcome, done.commit.id), (Done, one.head()));
    assert_eq!(one.files(), ["AGENTS.md", "a.txt"]);
    assert!(!ran.exists(), "{:?}", std::fs::read_to_string(&ran));
    assert!(elsewhere.accept().is_err(), "something went elsewhere");

    // The user's own name, by the account Haruspex knows.
    let by = one.there(&["log", "-1", "--format=%an <%ae>", "main"]);
    let id = one.people.as_ref().unwrap().id("bob");
    assert_eq!(by.trim(), format!("bob <{id}@haruspex.invalid>"));

    // The token is nowhere in the user's folder, and no copy is left over.
    let found = std::process::Command::new("grep")
        .args(["-rlF", &token])
        .arg(&base)
        .output()
        .unwrap();
    assert!(found.stdout.is_empty(), "{found:?}");
    let left = one.p.d.data_dir.join("app-toolchest/fetch");
    assert_eq!(std::fs::read_dir(left).unwrap().count(), 0);

    // Run plainly, git does start them.
    git(&one.p.root, &["status"]);
    one.write("b.txt", "b");
    git(&one.p.root, &["add", "."]);
    git(&one.p.root, &["commit", "-qm", "b"]);
    let said = std::fs::read_to_string(&ran).unwrap();
    assert!(said.contains("spy 2 "), "fsmonitor: {said}");
    assert!(said.contains("hooks/pre-commit"), "a hook: {said}");
    assert!(
        said.lines().any(|l| l.trim().ends_with("/spy")),
        "a named hook: {said}"
    );
    assert!(said.contains("-bsau"), "signing: {said}");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_repository_with_a_filter_is_refused_by_its_name() {
    let Some(one) = held().await else { return };
    let base = one.people.as_ref().unwrap().base.join("bob");
    let (spy, ran) = spy_in(&base);
    let clean = format!("\"{spy}\"");
    one.write(".gitattributes", "* filter=my.spy\n");
    let before = one.ours();
    for key in ["clean", "smudge", "process"] {
        let key = format!("filter.my.spy.{key}");
        assert!(git(&one.p.root, &["config", &key, &clean]).0);
        let why = one.push("Filtered").await.unwrap_err();
        assert!(why.contains("the filter 'my.spy'"), "{why}");
        assert!(upload::changes(&one.p.d, &one.p.session).await.is_err());
        assert!(git(&one.p.root, &["config", "--unset", &key]).0);
    }
    // Also one from their own settings for every repository.
    std::fs::write(base.join(".gitconfig"), "[filter \"all\"]\n\tclean = cat\n").unwrap();
    assert!(one.push("Filtered").await.unwrap_err().contains("'all'"));
    assert!(!ran.exists());
    assert_eq!((one.ours(), one.head()), (before.clone(), before));
    assert!(git(&one.p.root, &["config", "filter.my.spy.clean", &clean]).0);
    git(&one.p.root, &["add", "."]);
    assert!(ran.exists(), "git never ran it");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repository_that_points_at_someone_elses_files_brings_none_of_them() {
    let Some(one) = held().await else { return };
    let people = one.people.as_ref().unwrap();
    let eves = people.repository("eve", "private");
    std::fs::write(Path::new(&eves).join("diary.txt"), "eve's").unwrap();
    assert!(git(&eves, &["add", "."]).0);
    assert!(git(&eves, &["commit", "-qm", "diary"]).0);
    let secret = git(&eves, &["rev-parse", "HEAD"]).1.trim().to_string();
    let blob = git(&eves, &["rev-parse", "HEAD:diary.txt"])
        .1
        .trim()
        .to_string();
    let safe = |what: &str| {
        for object in [&secret, &blob] {
            let bare = one.apps.repo("game");
            assert!(
                !git(bare.to_str().unwrap(), &["cat-file", "-e", object]).0,
                "{what}"
            );
        }
        assert!(!one.files().iter().any(|f| f.contains("diary")), "{what}");
    };
    let dot_git = Path::new(&one.p.root).join(".git");

    // Its files.
    assert!(git(&one.p.root, &["config", "core.worktree", &eves]).0);
    let done = one.push("Theirs").await;
    safe(&format!("worktree: {done:?}"));
    git(&one.p.root, &["config", "--unset", "core.worktree"]);
    std::fs::remove_dir_all(&dot_git).unwrap();

    // Its objects, from a repository otherwise like the project's.
    assert!(
        git(
            &one.p.root,
            &[
                "clone",
                "-q",
                "--bare",
                one.apps.repo("game").to_str().unwrap(),
                ".git"
            ]
        )
        .0
    );
    assert!(git(&one.p.root, &["config", "core.bare", "false"]).0);
    std::fs::write(
        dot_git.join("objects/info/alternates"),
        format!("{eves}/.git/objects\n"),
    )
    .unwrap();
    assert!(git(&one.p.root, &["update-ref", "refs/heads/main", &secret]).0);
    let done = one.push("Theirs").await;
    assert!(done.is_err(), "{done:?}");
    safe("alternates");

    // All of it.
    std::fs::remove_dir_all(&dot_git).unwrap();
    std::fs::write(&dot_git, format!("gitdir: {eves}/.git\n")).unwrap();
    let done = one.push("Theirs").await;
    assert!(done.is_err(), "{done:?}");
    safe("a .git file");
}
