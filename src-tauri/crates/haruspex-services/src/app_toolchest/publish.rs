//! How a project's app stands, and putting its preview live: what the session
//! header shows and does. The agent's own way there is `app_promote`, which
//! asks ([`super::rules`]).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use haruspex_core::db::types::CodeLocation;
use haruspex_core::db::DeployTarget;
use haruspex_core::events::CoreEvent;
use haruspex_core::inference::CancellationToken;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::access::{self, Standing};
use super::client::{AppToolchest, ClientError};
use super::credentials::scrub;
use super::provision::{plainly, DeployOutcome};
use super::rules::is_commit;
use super::targets::Deploy;
use super::types::Job;
use super::work;
use crate::code::git::{self, Place};
use crate::sync_util::LockExt;

/// How long the header waits for the server before it says so.
const STATUS_WAIT: Duration = Duration::from_secs(15);
const GIT_WAIT: Duration = Duration::from_secs(10);

/// Why nothing is known about an app now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum DeployProblem {
    /// App Toolchest isn't connected in Settings.
    NotConnected,
    /// It was connected again since: the project has the old connection.
    Reconnect,
    Offline,
    SignIn,
    /// This connection may not use the app, or the app is gone.
    NoGrant,
    /// The server refused for a reason of its own.
    Refused,
}

/// A commit, with its first line when the project has it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct DeployCommit {
    pub id: String,
    pub subject: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct DeployState {
    pub target: DeployTarget,
    /// The app's page in App Toolchest.
    pub app_page: Option<String>,
    pub problem: Option<DeployProblem>,
    /// What the server said about `problem`, when it is worth reading.
    pub detail: Option<String>,
    /// `synced`, `syncing`, `failed`, `waiting_for_first_push`, or a newer
    /// word; none when the app isn't running.
    pub sync: Option<String>,
    pub preview: Option<DeployCommit>,
    pub live: Option<DeployCommit>,
    /// Commits on the branch that deploys which the preview doesn't have;
    /// none when the project doesn't have the preview's commit.
    #[ts(type = "number | null")]
    pub unpushed: Option<u32>,
    /// Files in the session's folder with changes that aren't committed.
    #[ts(type = "number")]
    pub uncommitted: u32,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct DeployPublishArgs {
    /// The caller's name for it: its events carry it, and a cancel gives it.
    pub id: String,
    pub session_id: String,
    /// The full id of the commit to put live.
    pub commit: String,
}

/// How publishing ended.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct DeployPublished {
    pub outcome: DeployOutcome,
    pub error: Option<String>,
    /// The end of the build's log, when it failed.
    pub log_tail: Option<String>,
}

/// The session's app and how it stands; none when its project has none.
pub async fn state(d: &Deploy, session_id: &str) -> Result<Option<DeployState>, String> {
    access::may_deploy(d)?;
    // Most people have none: nothing to run git for.
    if d.scope()?.db.deploy_targets()?.is_empty() {
        return Ok(None);
    }
    let at = d.session(session_id)?;
    let Some(target) = d.target_at(&at).await? else {
        return Ok(None);
    };
    let standing = tokio::time::timeout(STATUS_WAIT, access::standing(d, &target.app));
    let standing = match standing.await {
        Ok(standing) => standing?,
        Err(_) => Standing::Unknown(ClientError::Offline("it took too long".into())),
    };
    // App Toolchest's own pages are its admins'.
    let held = access::is_held(d.scopes.instance(), d.user.as_deref())?;
    let mut state = DeployState {
        app_page: (!held).then(|| app_page(d, &target.app)).flatten(),
        target,
        problem: None,
        detail: None,
        sync: None,
        preview: None,
        live: None,
        unpushed: None,
        uncommitted: 0,
    };
    match standing {
        Standing::SomeoneElses => return Ok(None),
        Standing::NoAccess => state.problem = Some(DeployProblem::NoGrant),
        Standing::Unknown(e) => state.problem = Some(problem_of(d, &e)),
        Standing::Theirs => {
            let asked = ask(d, &mut state);
            if tokio::time::timeout(STATUS_WAIT, asked).await.is_err() {
                state.problem = Some(DeployProblem::Offline);
            }
        }
    }
    look(&d.place(at.wsl_distro.as_deref())?, &at, &mut state).await;
    Ok(Some(state))
}

/// Why App Toolchest didn't say whose the app is.
fn problem_of(d: &Deploy, e: &ClientError) -> DeployProblem {
    match e {
        _ if d.server().is_err() => DeployProblem::NotConnected,
        ClientError::SignIn => DeployProblem::SignIn,
        ClientError::Offline(_) => DeployProblem::Offline,
        ClientError::Refused(_) | ClientError::Unreadable(_) => DeployProblem::Refused,
    }
}

/// The app's page, at the address the connection has.
fn app_page(d: &Deploy, app: &str) -> Option<String> {
    let connection = super::saved_connection(d.scopes.instance())?;
    let url = url::Url::parse(connection.remote_url()?).ok()?;
    Some(format!("{}/apps/{app}", url.origin().ascii_serialization()))
}

/// The server's side of `state`.
async fn ask(d: &Deploy, state: &mut DeployState) {
    let Ok(server) = d.server() else {
        state.problem = Some(DeployProblem::NotConnected);
        return;
    };
    if server != state.target.server_id {
        state.problem = Some(DeployProblem::Reconnect);
        return;
    }
    let at = AppToolchest::new(&d.mcp, &server);
    let app = state.target.app.clone();
    let commit = |id: String| DeployCommit { id, subject: None };
    match at.app_status(&app).await {
        Ok(status) => {
            state.preview = status.preview_commit.map(commit);
            state.live = status.live_commit.map(commit);
            state.target.preview_url = status.preview_url.or(state.target.preview_url.take());
            state.target.live_url = status.live_url.or(state.target.live_url.take());
        }
        Err(e) => {
            let (problem, detail) = why(&at, &app, e).await;
            (state.problem, state.detail) = (Some(problem), detail);
            return;
        }
    }
    match at.app_sync_status(&app).await {
        Ok(sync) => {
            state.sync = Some(sync.state);
            state.preview = sync.preview_commit.map(commit).or(state.preview.take());
        }
        // Not running, as the server says.
        Err(ClientError::Refused(said)) => state.detail = Some(scrub(&said)),
        Err(e) => {
            let (problem, detail) = why(&at, &app, e).await;
            (state.problem, state.detail) = (Some(problem), detail);
        }
    }
}

/// What a failed call about `app` means, and what the server said.
pub(super) async fn why(
    at: &AppToolchest<'_>,
    app: &str,
    e: ClientError,
) -> (DeployProblem, Option<String>) {
    match e {
        ClientError::SignIn => (DeployProblem::SignIn, None),
        ClientError::Offline(_) => (DeployProblem::Offline, None),
        // The server lists only the apps this connection may use.
        ClientError::Refused(said) => match at.apps_list().await {
            Ok(list) if !list.apps.iter().any(|a| a.name == app) => (DeployProblem::NoGrant, None),
            _ => (DeployProblem::Refused, Some(scrub(&said))),
        },
        ClientError::Unreadable(_) => (DeployProblem::Refused, Some(e.to_string())),
    }
}

/// The project's side of `state`: what git knows of the commits, and the
/// work that isn't in them.
async fn look(place: &Place, at: &CodeLocation, state: &mut DeployState) {
    let say = |args: Vec<String>| async move {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = git::run(place, &at.root, &args, GIT_WAIT, false).await;
        let out = out.ok().filter(|out| out.ok)?;
        Some(out.stdout.trim().to_string())
    };
    for commit in [&mut state.preview, &mut state.live].into_iter().flatten() {
        if is_commit(&commit.id) {
            let args = ["log", "-1", "--format=%s", &commit.id, "--"].map(String::from);
            commit.subject = say(args.into()).await;
        }
    }
    if let Some(preview) = state.preview.as_ref().filter(|c| is_commit(&c.id)) {
        let range = format!("{}..refs/heads/{}", preview.id, state.target.branch);
        let args = ["rev-list", "--count", &range, "--"].map(String::from);
        state.unpushed = say(args.into()).await.and_then(|n| n.parse().ok());
    }
    if let Ok(Some(st)) = git::status_in(place, &at.root).await {
        state.uncommitted = st.changed + st.untracked;
    }
}

/// The ones under way, by user and id.
type Running = HashMap<(Option<String>, String), CancellationToken>;
static RUNNING: LazyLock<Mutex<Running>> = LazyLock::new(Mutex::default);

/// Put exactly `commit` live, and wait for how it ends. A push that comes
/// meanwhile changes nothing.
pub async fn publish(d: &Deploy, args: DeployPublishArgs) -> Result<DeployPublished, String> {
    if !is_commit(&args.commit) {
        return Err("Publishing needs a full commit id.".into());
    }
    access::may_deploy(d)?;
    let key = (d.user.clone(), args.id.clone());
    let cancel = CancellationToken::new();
    {
        let mut all = RUNNING.lock_or_recover();
        if all.contains_key(&key) {
            return Err("That is already under way.".into());
        }
        all.insert(key.clone(), cancel.clone());
    }
    let d = d.clone();
    // In a task of its own: a browser that closes doesn't stop following it.
    // The server is asked only now, so that no cancel comes too early.
    let ended = tokio::spawn(async move {
        let ended = begin(&d, &args, &cancel).await;
        RUNNING.lock_or_recover().remove(&key);
        ended
    });
    let ended = ended
        .await
        .map_err(|e| format!("Publishing stopped: {e}"))??;
    let (outcome, error, log_tail) = match ended {
        Ok(None) => (DeployOutcome::Cancelled, None, None),
        Ok(Some(job)) if job.succeeded() => (DeployOutcome::Done, None, None),
        Ok(Some(job)) if job.status == "cancelled" => (DeployOutcome::Cancelled, None, None),
        Ok(Some(job)) => {
            let error = job.error.unwrap_or_else(|| "The build failed.".to_string());
            (DeployOutcome::Failed, Some(error), job.log_tail)
        }
        Err(e) => (DeployOutcome::Failed, Some(plainly(e)), None),
    };
    Ok(DeployPublished {
        outcome,
        error: error.as_deref().map(scrub),
        log_tail: log_tail.as_deref().map(scrub).filter(|l| !l.is_empty()),
    })
}

/// Find the app and publish to it, or say why that can't begin. No job when
/// it was cancelled before there was one.
async fn begin(
    d: &Deploy,
    args: &DeployPublishArgs,
    cancel: &CancellationToken,
) -> Result<Result<Option<Job>, ClientError>, String> {
    let target = d.required(&args.session_id).await?;
    let server = d.server()?;
    if server != target.server_id {
        return Err("App Toolchest was connected again. Reconnect this project first.".into());
    }
    // It may be taken away from here on, which stops this.
    let _work = work::begin(d.user.as_deref(), &target.app, cancel);
    access::may_use(d, &target.app).await?;
    if cancel.is_cancelled() {
        return Ok(Ok(None));
    }
    Ok(follow(d, &server, &target, args, cancel).await.map(Some))
}

async fn follow(
    d: &Deploy,
    server: &str,
    target: &DeployTarget,
    args: &DeployPublishArgs,
    cancel: &CancellationToken,
) -> Result<Job, ClientError> {
    let at = AppToolchest::new(&d.mcp, server);
    let started = at.app_promote(&target.app, &args.commit).await?;
    let mut said = None;
    let progress = |job: &Job| {
        if job.step == said {
            return;
        }
        said.clone_from(&job.step);
        if let Ok(scope) = d.scope() {
            scope.events.publish(CoreEvent::DeployPublishing {
                id: args.id.clone(),
                app: target.app.clone(),
                step: job.step.clone(),
            });
        }
    };
    tokio::select! {
        ended = at.wait_for_job(&started.job_id, progress) => return ended,
        () = cancel.cancelled() => {}
    }
    match at.job_cancel(&started.job_id).await {
        // It ended just before, or is past stopping: how it ends says.
        Ok(_) | Err(ClientError::Refused(_)) => {}
        Err(e) => return Err(e),
    }
    at.wait_for_job(&started.job_id, |_| {}).await
}

/// Stop publishing, whose own call then answers. The live site stays as it is.
pub fn cancel(d: &Deploy, id: &str) -> Result<(), String> {
    access::may_deploy(d)?;
    let key = (d.user.clone(), id.to_string());
    if let Some(cancel) = RUNNING.lock_or_recover().get(&key) {
        cancel.cancel();
    }
    Ok(())
}
