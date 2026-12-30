//! Committing a project and pushing it to its app, for the agent's
//! `deploy_push` and the session header's **Push**.
//!
//! A server user who isn't an admin controls their repository and its
//! settings, and those can name programs for git to run or point at someone
//! else's files. So git works on it only in the sandbox ([`Place::Held`]),
//! with such programs off as well, and what it hands over is a bundle. That
//! goes into a repository of Haruspex's own ([`Own`]), which is what reaches
//! the app: the project never sees the token. An admin's and the desktop's
//! projects have git access of their own, and are pushed with it.

use std::collections::HashSet;
use std::time::Duration;

use haruspex_core::db::types::CodeLocation;
use haruspex_core::db::DeployTarget;
use haruspex_core::inference::CancellationToken;
use haruspex_core::tools::deploy::{DeployCaller, PushAnswer, PushRequest};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::access;
use super::client::{AppToolchest, ClientError};
use super::credentials::{self, scrub};
use super::provision::plainly;
use super::publish::DeployCommit;
use super::rules;
use super::sandboxed_git::{self, Own};
use super::takeover;
use super::targets::Deploy;
use super::work;
use crate::code::git::{self, Place, RawOutput, GIT_TIMEOUT, WORKTREE_TIMEOUT};

pub(super) const DIVERGED: &str = "The app has commits on main that this project doesn't have, so \
     nothing was pushed. Bring them into the project first.";

/// How long a push waits for the preview, and how often it looks.
const SYNC_WAIT: Duration = Duration::from_secs(120);
const SYNC_PAUSE: Duration = Duration::from_secs(2);

/// The largest file that is committed.
const BIGGEST: u64 = 50_000_000;

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct DeployPushArgs {
    pub session_id: String,
    /// The commit message; needed when there is something to commit.
    #[ts(optional)]
    pub message: Option<String>,
    /// What to commit, from the repository's top; every change without it.
    #[ts(optional)]
    pub files: Option<Vec<String>>,
    /// The commit the user said yes to when they were asked.
    #[ts(optional)]
    pub agreed: Option<String>,
}

/// A file with changes that aren't committed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct DeployChange {
    /// From the repository's top.
    pub path: String,
    /// Why it isn't committed, when it can't be.
    pub refused: Option<String>,
}

/// What a push would start from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct DeployChanges {
    pub files: Vec<DeployChange>,
    /// Why they can't be pushed from here.
    pub blocked: Option<String>,
}

/// How a push stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum DeployPushOutcome {
    /// The preview has it.
    Done,
    /// It was pushed, and the preview couldn't take it.
    Failed,
    /// It was pushed, and the preview isn't there yet.
    Waiting,
    /// Not pushed: the user is asked first.
    Ask,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct DeployPushed {
    pub outcome: DeployPushOutcome,
    pub commit: DeployCommit,
    /// Whether the app has a commit it didn't have before.
    pub new: bool,
    /// What the push does, to go on `ask`.
    pub question: Option<String>,
    pub error: Option<String>,
    /// The end of the preview's log, when it failed.
    pub log_tail: Option<String>,
}

/// A project's repository, and how git runs on it.
struct Project {
    place: Place,
    /// The repository's top.
    top: String,
    /// The branch checked out; none on a detached HEAD.
    on: Option<String>,
    /// Settings every call gets, over the repository's own.
    env: Vec<String>,
}

/// What to commit, and the folder its paths start from.
struct Chosen {
    dir: String,
    files: Vec<String>,
}

/// `files` that aren't committed yet, and which of them are deleted.
struct Changed {
    files: Vec<String>,
    deleted: HashSet<String>,
}

/// Settings for git from its environment, over every file's.
fn overrides(settings: &[(String, String)]) -> Vec<String> {
    let mut env = vec![format!("GIT_CONFIG_COUNT={}", settings.len())];
    for (n, (key, value)) in settings.iter().enumerate() {
        env.push(format!("GIT_CONFIG_KEY_{n}={key}"));
        env.push(format!("GIT_CONFIG_VALUE_{n}={value}"));
    }
    env
}

/// The `<name>` of a setting `<section>.<name>.<key>`.
fn named<'a>(setting: &'a str, section: &str, keys: &[&str]) -> Option<&'a str> {
    let (name, key) = setting.strip_prefix(section)?.rsplit_once('.')?;
    keys.contains(&key).then_some(name)
}

impl Project {
    /// The repository `at` is in. Nothing of it was run when this is done,
    /// and nothing it names will be by what follows, for a held user.
    async fn open(d: &Deploy, at: &CodeLocation) -> Result<Self, String> {
        let place = d.place(at.wsl_distro.as_deref())?;
        let (top, _, _) = git::locate(&place, &at.root)
            .await?
            .ok_or("This folder is in no git repository.")?;
        let mut project = Self {
            place,
            top,
            on: None,
            env: Vec::new(),
        };
        let list = ["config", "--list", "--show-scope", "--name-only", "-z"];
        let listed = project.ok(&list).await?;
        let listed = String::from_utf8_lossy(&listed).into_owned();
        // Scope, name, scope, name.
        let words: Vec<&str> = listed.split_terminator('\0').collect();
        let all: Vec<(&str, &str)> = words
            .as_chunks()
            .0
            .iter()
            .map(|[scope, key]| (*scope, *key))
            .collect();

        let mut set: Vec<(String, String)> = Vec::new();
        if matches!(project.place, Place::Held(_)) {
            // The computer's own settings are an admin's.
            let filter = all.iter().filter(|(scope, _)| *scope != "system");
            let mut filter = filter
                .filter_map(|(_, key)| named(key, "filter.", &["clean", "smudge", "process"]));
            if let Some(name) = filter.next() {
                return Err(format!(
                    "This project's git settings define the filter '{name}', a program that \
                     changes files as they are committed. Haruspex can't push it. Remove the \
                     filter first."
                ));
            }
            for (key, value) in [
                ("core.hooksPath", "/dev/null"),
                ("core.fsmonitor", "false"),
                ("commit.gpgSign", "false"),
                ("log.showSignature", "false"),
                ("submodule.recurse", "false"),
                ("diff.ignoreSubmodules", "dirty"),
                ("gc.auto", "0"),
                ("maintenance.auto", "false"),
            ] {
                set.push((key.into(), value.into()));
            }
            for (_, key) in &all {
                if let Some(name) = named(key, "hook.", &["command"]) {
                    set.push((format!("hook.{name}.enabled"), "false".into()));
                }
            }
        }
        // The server's account has no name to commit with.
        if let Some(id) = &d.user {
            let has = |key: &str| all.iter().any(|(_, k)| *k == key);
            if !has("user.name") {
                let user = d.scopes.instance().get_user(id)?;
                let name = user.ok_or("This user was removed.")?.name;
                set.push(("user.name".into(), name));
            }
            if !has("user.email") {
                set.push(("user.email".into(), format!("{id}@haruspex.invalid")));
            }
        }
        if !set.is_empty() {
            project.env = overrides(&set);
        }
        if matches!(project.place, Place::Held(_)) {
            // A missing object is never fetched, by whatever transport the
            // repository names.
            project.env.push("GIT_NO_LAZY_FETCH=1".into());
            project.env.push("GIT_ALLOW_PROTOCOL=".into());
        }
        let head = project.git(&["symbolic-ref", "--short", "-q", "HEAD"]);
        let head = head.await?;
        let head = String::from_utf8_lossy(&head.stdout).trim().to_string();
        project.on = Some(head).filter(|h| !h.is_empty());
        Ok(project)
    }

    async fn run(
        &self,
        dir: &str,
        args: &[&str],
        paths: Option<&[String]>,
    ) -> Result<RawOutput, String> {
        let mut env = self.env.clone();
        // A path is a path, whatever is in its name.
        env.push("GIT_LITERAL_PATHSPECS=1".into());
        let write = matches!(args[0], "add" | "commit");
        let timeout = if write { WORKTREE_TIMEOUT } else { GIT_TIMEOUT };
        let paths = paths.map(|p| p.join("\0").into_bytes());
        git::run_raw(
            &self.place,
            dir,
            args,
            timeout,
            write,
            &env,
            paths.as_deref(),
        )
        .await
    }

    async fn git(&self, args: &[&str]) -> Result<RawOutput, String> {
        self.run(&self.top, args, None).await
    }

    async fn ok(&self, args: &[&str]) -> Result<Vec<u8>, String> {
        let out = self.git(args).await?;
        match out.ok {
            true => Ok(out.stdout),
            false => Err(why(&out, args[0])),
        }
    }

    /// The commit of the branch `name`; none when it has none.
    async fn commit_of(&self, name: &str) -> Result<Option<String>, String> {
        let branch = format!("refs/heads/{name}^{{commit}}");
        let out = self.git(&["rev-parse", "--verify", "-q", &branch]).await?;
        let commit = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Ok(out.ok.then_some(commit))
    }

    async fn changed(&self, chosen: Option<&Chosen>) -> Result<Changed, String> {
        let mut args = vec![
            "status",
            "--porcelain=v2",
            "-z",
            "--untracked-files=all",
            "--no-renames",
            "--ignore-submodules=dirty",
        ];
        let mut dir = self.top.as_str();
        if let Some(chosen) = chosen {
            args.push("--");
            args.extend(chosen.files.iter().map(String::as_str));
            dir = &chosen.dir;
        }
        let out = self.run(dir, &args, None).await?;
        if !out.ok {
            return Err(why(&out, "status"));
        }
        read_status(&String::from_utf8_lossy(&out.stdout))
    }

    /// Why files among `changed` may not be committed.
    async fn refused(&self, changed: &Changed) -> Result<Vec<DeployChange>, String> {
        let there = |f: &&String| !changed.deleted.contains(*f);
        let mut keys = HashSet::new();
        if changed.files.iter().any(|f| there(&f)) {
            let out = self
                .git(&[
                    "grep",
                    "--untracked",
                    "--no-recurse-submodules",
                    "--full-name",
                    "-I",
                    "-l",
                    "-z",
                    "-E",
                    "-e",
                    "^-----BEGIN ([A-Z0-9]+ )*PRIVATE KEY( BLOCK)?-----",
                ])
                .await?;
            // None found is no success, and says nothing.
            if !out.ok && !out.stderr.is_empty() {
                return Err(why(&out, "grep"));
            }
            let found = String::from_utf8_lossy(&out.stdout).into_owned();
            keys.extend(found.split_terminator('\0').map(str::to_string));
        }
        let why = |file: &String| {
            let name = file.rsplit('/').next().unwrap_or(file);
            if keys.contains(file) {
                return Some("holds a private key");
            }
            if looks_secret(name) {
                return Some("looks like a secret");
            }
            let path = self.place.host_path(&self.place.join(&self.top, file));
            let size = std::fs::symlink_metadata(path).map_or(0, |m| m.len());
            (size > BIGGEST).then_some("is over 50 MB")
        };
        let all = changed.files.iter().filter(there);
        Ok(all
            .filter_map(|file| {
                Some(DeployChange {
                    path: file.clone(),
                    refused: Some(why(file)?.to_string()),
                })
            })
            .collect())
    }

    /// Commit the changes, or the chosen ones. Nothing when there are none.
    async fn commit(&self, message: &str, chosen: Option<&Chosen>) -> Result<(), String> {
        const FROM: [&str; 2] = ["--pathspec-from-file=-", "--pathspec-file-nul"];
        let (dir, files) = match chosen {
            Some(c) => (&c.dir, Some(&c.files[..])),
            None => (&self.top, None),
        };
        let mut add = vec!["add", "-A"];
        let mut commit = vec!["commit", "-q", "-m", message];
        if files.is_some() {
            add.extend(FROM);
            commit.extend(FROM);
        }
        for args in [add, commit] {
            let out = self.run(dir, &args, files).await?;
            let said = String::from_utf8_lossy(&out.stdout);
            // Files that differ only in their line endings, say.
            if !out.ok && !said.contains("nothing to commit") && !said.contains("nothing added") {
                return Err(format!("Nothing was pushed. {}", why(&out, args[0])));
            }
        }
        Ok(())
    }
}

/// What git said when it failed.
fn why(out: &RawOutput, what: &str) -> String {
    let said = match out.stderr.is_empty() {
        true => String::from_utf8_lossy(&out.stdout).trim().to_string(),
        false => out.stderr.clone(),
    };
    match said.is_empty() {
        true => format!("git {what} failed."),
        false => said,
    }
}

/// The files in `git status --porcelain=v2 -z`, without renames.
fn read_status(said: &str) -> Result<Changed, String> {
    let mut changed = Changed {
        files: Vec::new(),
        deleted: HashSet::new(),
    };
    for entry in said.split_terminator('\0') {
        let path = match entry.as_bytes().first() {
            Some(b'?') => entry.get(2..),
            Some(b'1') => entry.splitn(9, ' ').nth(8),
            Some(b'u') => return Err("Solve the merge conflicts first.".into()),
            _ => None,
        };
        let Some(path) = path else { continue };
        if entry.starts_with('1') && entry[2..4].contains('D') {
            changed.deleted.insert(path.to_string());
        }
        changed.files.push(path.to_string());
    }
    Ok(changed)
}

/// Whether a file called `name` is one that holds secrets.
fn looks_secret(name: &str) -> bool {
    let name = name.to_lowercase();
    let example = [".example", ".sample", ".template", ".dist"];
    let env = name.starts_with(".env") && !example.iter().any(|e| name.ends_with(e));
    let key = ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"].contains(&name.as_str());
    let store = [".p12", ".pfx", ".ppk", ".jks", ".keystore", ".kdbx"];
    env || key || store.iter().any(|e| name.ends_with(e))
}

/// The files, each with why it is refused.
fn named_files(refused: &[DeployChange]) -> String {
    const MOST: usize = 20;
    let mut said: Vec<String> = refused
        .iter()
        .take(MOST)
        .map(|f| format!("{} {}", f.path, f.refused.as_deref().unwrap_or_default()))
        .collect();
    if refused.len() > MOST {
        said.push(format!("{} more", refused.len() - MOST));
    }
    said.join(", ")
}

/// Why the changes in `project` can't be pushed from where they are.
fn on_another_branch(project: &Project, target: &DeployTarget) -> Option<String> {
    let deploys = &target.branch;
    match &project.on {
        Some(on) if on == deploys => None,
        Some(on) => Some(format!(
            "This folder is on the branch {on}, and only {deploys} deploys. Commit the changes \
             here, merge them into {deploys}, then push."
        )),
        None => Some(format!(
            "This folder is on no branch, and only {deploys} deploys. Switch to it first."
        )),
    }
}

/// The files the session's project has changed since its last commit.
pub async fn changes(d: &Deploy, session_id: &str) -> Result<DeployChanges, String> {
    let target = d.required(session_id).await?;
    let project = Project::open(d, &d.session(session_id)?).await?;
    let changed = project.changed(None).await?;
    let mut files = project.refused(&changed).await?;
    let refused: HashSet<String> = files.iter().map(|f| f.path.clone()).collect();
    let rest = changed.files.into_iter().filter(|f| !refused.contains(f));
    files.extend(rest.map(|path| DeployChange {
        path,
        refused: None,
    }));
    let blocked = on_another_branch(&project, &target).filter(|_| !files.is_empty());
    Ok(DeployChanges { files, blocked })
}

/// Commit and push the session's project, and wait for its preview.
pub async fn push(d: &Deploy, args: DeployPushArgs) -> Result<DeployPushed, String> {
    let target = d.required(&args.session_id).await?;
    let at = d.session(&args.session_id)?;
    let d = d.clone();
    // In a task of its own: a browser that closes doesn't stop it halfway.
    let done = tokio::spawn(async move {
        let request = PushRequest {
            message: args.message.unwrap_or_default(),
            files: args.files,
            agreed: args.agreed,
        };
        push_at(&d, &at, &target, request, false).await
    });
    let done = done.await.map_err(|e| format!("The push stopped: {e}"))?;
    done.map_err(|e| scrub(&e))
}

/// [`push`] for an agent, whose files are named from its folder.
pub(super) async fn for_agent(
    d: &Deploy,
    request: PushRequest,
    caller: &DeployCaller,
) -> Result<PushAnswer, String> {
    access::may_deploy(d)?;
    let at = caller.at.as_ref().ok_or("This turn has no folder.")?;
    let target = d.target_at(at).await?;
    let target = target.ok_or("This project doesn't deploy to App Toolchest.")?;
    access::agent_may_use(d, &target.app).await?;
    let done = push_at(d, at, &target, request, true).await;
    let done = done.map_err(|e| scrub(&e))?;
    let short = done.commit.id.get(..10).unwrap_or(&done.commit.id);
    let subject = done.commit.subject.as_deref().unwrap_or_default();
    let app = &target.app;
    let first = match done.new {
        true => format!("Pushed commit {short} ({subject}) to {app}."),
        false => format!("There was nothing new to push: {app} already has commit {short}."),
    };
    let error = done.error.unwrap_or_default();
    Ok(match done.outcome {
        DeployPushOutcome::Ask => PushAnswer::Ask {
            why: done.question.unwrap_or_default(),
            commit: done.commit.id,
        },
        DeployPushOutcome::Done => PushAnswer::Pushed {
            said: format!("{first} The preview runs it."),
            failed: false,
        },
        DeployPushOutcome::Waiting => PushAnswer::Pushed {
            said: format!(
                "{first} The preview doesn't have it yet. {error} Call app_sync_status until it \
                 is synced."
            ),
            failed: false,
        },
        DeployPushOutcome::Failed => PushAnswer::Pushed {
            said: format!(
                "{first} The preview couldn't take it: {error}\n\n{}\n\nFix the cause and call \
                 deploy_push again.",
                done.log_tail.unwrap_or_default()
            ),
            failed: true,
        },
    })
}

/// Push the project at `at` to `target`, whose app the caller may use. Paths
/// start `from_folder`, or from the repository's top.
async fn push_at(
    d: &Deploy,
    at: &CodeLocation,
    target: &DeployTarget,
    request: PushRequest,
    from_folder: bool,
) -> Result<DeployPushed, String> {
    if d.server()? != target.server_id {
        return Err("App Toolchest was connected again. Reconnect this project first.".into());
    }
    takeover::finish_first(d, &target.app).await?;
    // Cancelled when the app is taken from them.
    let taken = CancellationToken::new();
    let _work = work::begin(d.user.as_deref(), &target.app, &taken);
    let project = Project::open(d, at).await?;
    let branch = &target.branch;
    let own = match project.place {
        Place::Held(_) => {
            let access = credentials::saved(&d.data_dir, &target.id)?;
            Some(Own::new(&d.data_dir, &target.git_url, &access).await?)
        }
        _ => None,
    };
    let head = match &own {
        Some(own) => own.head().await?,
        None => app_head(&project, &target.git_url).await?,
    };
    let before = project.commit_of(branch).await?;
    if let Some(head) = &head {
        let known = match &before {
            Some(ours) => {
                let args = ["merge-base", "--is-ancestor", head, ours];
                project.git(&args).await?.ok
            }
            None => false,
        };
        if !known {
            return Err(DIVERGED.into());
        }
    }

    if request.agreed.is_none() {
        let chosen = request.files.map(|files| Chosen {
            dir: if from_folder { &at.root } else { &project.top }.clone(),
            files,
        });
        commit(&project, target, request.message.trim(), chosen).await?;
    }
    let commit = project.commit_of(branch).await?;
    let commit = commit.ok_or_else(|| format!("There is no commit on {branch} to push yet."))?;
    let mut pushed = DeployPushed {
        outcome: DeployPushOutcome::Done,
        new: head.as_ref() != Some(&commit),
        commit: DeployCommit {
            id: commit.clone(),
            subject: None,
        },
        question: None,
        error: None,
        log_tail: None,
    };
    if pushed.new {
        let (place, dir) = match &own {
            Some(own) => {
                let from = (&project.place, project.top.as_str(), &project.env[..]);
                pushed.commit.id = own.take(from, branch, head.as_deref()).await?;
                (Place::Host, own.at())
            }
            None => (project.place.clone(), project.top.clone()),
        };
        let commit = pushed.commit.id.clone();
        let log = ["log", "-1", "--no-show-signature", "--format=%s", &commit];
        let subject = git::run_ok(&place, &dir, &log, GIT_TIMEOUT, false).await?;
        pushed.commit.subject = Some(subject.trim().to_string());
        if request.agreed.as_ref() != Some(&commit) {
            let at = (&place, dir.as_str());
            if let Some(why) = rules::question(d, target, at, head.as_deref(), &commit).await {
                pushed.outcome = DeployPushOutcome::Ask;
                pushed.question = Some(why.into());
                return Ok(pushed);
            }
        }
        let push = async {
            // It may have been taken away while git worked.
            access::may_use(d, &target.app).await?;
            match &own {
                Some(own) => own.push(&commit).await,
                None => sandboxed_git::push(&place, &dir, &target.git_url, &commit).await,
            }
        };
        tokio::select! {
            done = push => done?,
            () = taken.cancelled() => return Err(access::SOMEONE_ELSES.into()),
        }
    }
    tokio::select! {
        () = follow(d, target, &mut pushed) => Ok(pushed),
        () = taken.cancelled() => Err(access::SOMEONE_ELSES.into()),
    }
}

/// The commit of the app's `main`, asked with the project's own git access.
async fn app_head(project: &Project, git_url: &str) -> Result<Option<String>, String> {
    let args = ["ls-remote", git_url, "refs/heads/main"];
    let out = git::run_ok(&project.place, &project.top, &args, GIT_TIMEOUT, false).await?;
    Ok(out.split_whitespace().next().map(str::to_string))
}

/// Commit what `project` has changed, unless something speaks against it.
async fn commit(
    project: &Project,
    target: &DeployTarget,
    message: &str,
    chosen: Option<Chosen>,
) -> Result<(), String> {
    if chosen.as_ref().is_some_and(|c| c.files.is_empty()) {
        return Ok(());
    }
    let changed = project.changed(chosen.as_ref()).await?;
    if changed.files.is_empty() {
        return match chosen {
            Some(chosen) => Err(format!(
                "Nothing was pushed: there are no changes in {}.",
                chosen.files.join(", ")
            )),
            None => Ok(()),
        };
    }
    if let Some(why) = on_another_branch(project, target) {
        return Err(why);
    }
    let refused = project.refused(&changed).await?;
    if !refused.is_empty() {
        return Err(format!(
            "Nothing was committed or pushed: {}. Add what doesn't belong in the project to \
             .gitignore, or choose the files to commit.",
            named_files(&refused)
        ));
    }
    if message.is_empty() {
        return Err("Write a commit message first.".into());
    }
    project.commit(message, chosen.as_ref()).await
}

/// Wait until the preview has the pushed commit, or can't take it.
async fn follow(d: &Deploy, target: &DeployTarget, pushed: &mut DeployPushed) {
    let at = AppToolchest::new(&d.mcp, &target.server_id);
    let until = tokio::time::Instant::now() + SYNC_WAIT;
    let mut failed = false;
    loop {
        let sync = tokio::time::timeout_at(until, at.app_sync_status(&target.app)).await;
        match sync {
            Ok(Ok(sync)) => {
                let ours = sync.main_head.as_ref() == Some(&pushed.commit.id);
                match sync.state.as_str() {
                    "synced" if ours => {
                        pushed.outcome = DeployPushOutcome::Done;
                        return;
                    }
                    // Said twice: the first may still be the sync before it.
                    "failed" if ours && failed => {
                        let job = sync.last_job;
                        let (error, log) = job.map_or((None, None), |j| (j.error, j.log_tail));
                        let error = error.unwrap_or_else(|| "The sync failed.".into());
                        pushed.outcome = DeployPushOutcome::Failed;
                        pushed.error = Some(scrub(&error));
                        pushed.log_tail = log.map(|l| scrub(&l)).filter(|l| !l.is_empty());
                        return;
                    }
                    state => failed = state == "failed",
                }
            }
            // It isn't running, say. The push itself went through.
            Ok(Err(e @ (ClientError::Refused(_) | ClientError::SignIn))) => {
                pushed.outcome = DeployPushOutcome::Waiting;
                pushed.error = Some(scrub(&plainly(e)));
                return;
            }
            Ok(Err(_)) => {}
            Err(_) => break,
        }
        if tokio::time::Instant::now() + SYNC_PAUSE >= until {
            break;
        }
        tokio::time::sleep(SYNC_PAUSE).await;
    }
    pushed.outcome = DeployPushOutcome::Waiting;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secrets_name_is_known_and_an_examples_is_not_one() {
        for name in [
            ".env",
            ".ENV",
            ".env.local",
            ".envrc",
            "id_ed25519",
            "a.p12",
        ] {
            assert!(looks_secret(name), "{name}");
        }
        for name in [
            ".env.example",
            "env.ts",
            "id_rsa.pub",
            "deck.key",
            "cert.pem",
        ] {
            assert!(!looks_secret(name), "{name}");
        }
    }

    #[test]
    fn the_status_names_each_file_and_whether_it_is_gone() {
        let said = "1 .M N... 100644 100644 100644 a a a b.txt\0\
                    1 .D N... 100644 100644 000000 a a old file.txt\0? new\nline\0";
        let changed = read_status(said).unwrap();
        assert_eq!(changed.files, ["a b.txt", "old file.txt", "new\nline"]);
        assert_eq!(changed.deleted, HashSet::from(["old file.txt".to_string()]));
        assert!(read_status("u UU N... 1 1 1 1 a a a f\0").is_err());
    }
}
