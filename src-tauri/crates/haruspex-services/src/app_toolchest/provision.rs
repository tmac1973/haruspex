//! Making an App Toolchest app for a project, as one operation: create the
//! app, wait for the server to set it up, get git access, clone it (or add
//! it to a repository that is there), and remember it.
//!
//! An operation that failed or was stopped is kept, and a retry goes on after
//! the last step that was done. The server removes an app whose creation
//! failed or was stopped, so that starts over; once the app is there it
//! stays, since a client can't delete one, and the answer says so.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use haruspex_core::db::DeployTarget;
use haruspex_core::events::{CoreEvent, DeployStep};
use haruspex_core::inference::CancellationToken;
use haruspex_core::services::host_folders::check_folder_name;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::access;
use super::client::{AppToolchest, ClientError};
use super::credentials::{self, scrub};
use super::existing;
use super::sandboxed_git;
use super::takeover;
use super::targets::{repo_dir, Deploy, CHANGING};
use super::types::{AppConnection, Job, JobStarted, Template};
use super::work;
use crate::code::git::{self, Place};
use crate::sync_util::LockExt;

/// The branch a new app's code is on, and which App Toolchest previews.
const MAIN: &str = "main";

/// How long a stopped creation may take to wind down on the server.
const CANCEL_WAIT: Duration = Duration::from_secs(60);

/// Between two looks at an app that is being set up.
const APP_PAUSE: Duration = Duration::from_secs(2);

const COULDNT_SET_UP: &str = "App Toolchest couldn't set the app up.";

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct DeployProvisionArgs {
    /// The caller's name for the operation: its events carry it, and a retry
    /// or a cancel gives it.
    pub id: String,
    /// The app's name.
    pub app: String,
    pub template: String,
    /// With `name`, the folder the new project goes in; without, a folder of
    /// the repository that gets the app.
    pub folder: String,
    /// Windows: the WSL distro `folder` is in; none for This PC.
    #[ts(optional = nullable)]
    pub wsl_distro: Option<String>,
    /// The new project's name.
    #[ts(optional = nullable)]
    pub name: Option<String>,
    /// Without `name`: the project's branch that deploys; none for the one
    /// checked out.
    #[ts(optional = nullable)]
    pub branch: Option<String>,
    /// The app is there and the caller's: `name` gets its code. `template`
    /// says nothing then.
    #[serde(default)]
    #[ts(optional = nullable)]
    pub open: Option<bool>,
}

#[derive(Clone, Debug, Deserialize, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct DeployOperationArgs {
    pub id: String,
}

/// A kind of app the server can make.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
pub struct DeployTemplate {
    pub id: String,
    pub title: String,
    pub description: String,
    /// It can take a project that has code of its own.
    pub supports_empty: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "snake_case")]
pub enum DeployOutcome {
    Done,
    Failed,
    Cancelled,
}

/// How an operation ended, or stands until it is retried.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct DeployProvisioned {
    pub outcome: DeployOutcome,
    /// The step that failed or was stopped, where a retry goes on.
    pub step: Option<DeployStep>,
    pub error: Option<String>,
    /// The app is on the server, and stays there.
    pub app_made: bool,
    /// The project's folder, once done.
    pub root: Option<String>,
    pub wsl_distro: Option<String>,
    pub target: Option<DeployTarget>,
}

/// Where the app's code goes.
enum Project {
    /// Into the new folder `name` in `parent`.
    New { parent: String, name: String },
    /// Into the repository at `root`, which has code of its own.
    Existing {
        root: String,
        branch: Option<String>,
    },
}

/// What an operation has done so far.
struct Progress {
    next: DeployStep,
    job_id: Option<String>,
    /// The request that asked for the app, when its user is held to apps of
    /// their own (`access`).
    request: Option<String>,
    /// The app's id, once `request` is known to have made it.
    app_id: Option<String>,
    app_made: bool,
    connection: Option<AppConnection>,
    /// The project's folder, once it has the app.
    root: Option<String>,
}

struct Operation {
    d: Deploy,
    id: String,
    app: String,
    template: String,
    wsl_distro: Option<String>,
    project: Project,
    /// The target's id, which names its credential.
    target_id: String,
    /// Held while the operation runs.
    progress: tokio::sync::Mutex<Progress>,
    /// Stops the current run.
    cancel: Mutex<CancellationToken>,
}

/// Why a step didn't go through.
enum Stop {
    Failed(String),
    Cancelled,
}

impl From<String> for Stop {
    fn from(e: String) -> Self {
        Self::Failed(e)
    }
}

impl From<ClientError> for Stop {
    fn from(e: ClientError) -> Self {
        Self::Failed(plainly(e))
    }
}

/// What to tell the user. Why nothing answered is the transport's own words,
/// which go to the log.
pub(super) fn plainly(e: ClientError) -> String {
    let ClientError::Offline(why) = e else {
        return e.to_string();
    };
    log::warn!("[app-toolchest] no answer: {}", scrub(&why));
    "App Toolchest doesn't answer. Check that it is running.".to_string()
}

/// The operations under way or waiting for a retry, by user and id.
type Operations = HashMap<(Option<String>, String), Arc<Operation>>;
static OPERATIONS: LazyLock<Mutex<Operations>> = LazyLock::new(Default::default);

fn operation(d: &Deploy, id: &str) -> Result<Arc<Operation>, String> {
    OPERATIONS
        .lock_or_recover()
        .get(&(d.user.clone(), id.to_string()))
        .cloned()
        .ok_or_else(|| "There is nothing to continue. Start again.".to_string())
}

/// The kinds of app the connected server offers, in its order.
pub async fn templates(d: &Deploy) -> Result<Vec<DeployTemplate>, String> {
    access::may_deploy(d)?;
    let server = d.server()?;
    let list = AppToolchest::new(&d.mcp, &server).templates_list().await;
    let list = list.map_err(|e| scrub(&plainly(e)))?;
    let named = |t: Template| DeployTemplate {
        title: if t.title.is_empty() {
            t.id.clone()
        } else {
            t.title
        },
        id: t.id,
        description: t.description,
        supports_empty: t.supports_empty,
    };
    Ok(list.templates.into_iter().map(named).collect())
}

/// Make the app `args` asks for, until it is done, fails or is stopped.
pub async fn start(d: &Deploy, args: DeployProvisionArgs) -> Result<DeployProvisioned, String> {
    access::may_deploy(d)?;
    let op = Arc::new(prepare(d, args).await?);
    {
        let mut all = OPERATIONS.lock_or_recover();
        let key = (d.user.clone(), op.id.clone());
        if all.contains_key(&key) {
            return Err("That is already under way.".into());
        }
        all.insert(key, op.clone());
    }
    run(op).await
}

/// Go on with a failed or stopped operation, after its last finished step.
pub async fn retry(d: &Deploy, id: &str) -> Result<DeployProvisioned, String> {
    access::may_deploy(d)?;
    run(operation(d, id)?).await
}

/// Stop an operation, whose own call then answers. One that isn't running is
/// given up: there is no retry after this.
pub async fn cancel(d: &Deploy, id: &str) -> Result<(), String> {
    access::may_deploy(d)?;
    let Ok(op) = operation(d, id) else {
        return Ok(());
    };
    let Ok(progress) = op.progress.try_lock() else {
        op.cancel.lock_or_recover().cancel();
        return Ok(());
    };
    OPERATIONS
        .lock_or_recover()
        .remove(&(d.user.clone(), id.to_string()));
    op.undo(&progress).await;
    if let Some(c) = &progress.connection {
        // Nobody has the token any more.
        let revoked = match access::may_use(d, &c.app).await {
            Ok(()) => d.revoke_unused(&c.app, &c.git_url).await,
            Err(e) => Err(e),
        };
        if let Err(e) = revoked {
            log::warn!(
                "[app-toolchest] an unused token wasn't revoked: {}",
                scrub(&e)
            );
        }
    }
    Ok(())
}

/// Check what can be checked before anything is made on the server.
async fn prepare(d: &Deploy, args: DeployProvisionArgs) -> Result<Operation, String> {
    let open = args.open == Some(true);
    if args.id.is_empty() || args.app.trim().is_empty() || (args.template.is_empty() && !open) {
        return Err("Name the app and its template.".into());
    }
    let server = d.server()?;
    if open {
        can_open(d, &server, &args).await?;
    }
    let (place, at) = existing::locate(d, &args.folder, args.wsl_distro.as_deref()).await?;
    let folder = at.root.clone();
    let project = match &args.name {
        Some(name) => {
            let name = check_folder_name(name)?.to_string();
            if place.exists(&place.join(&folder, &name)) {
                return Err(git::already_there(&name));
            }
            Project::New {
                parent: folder,
                name,
            }
        }
        None => {
            if repo_dir(&place, &folder).await?.is_none() {
                return Err("This project has no git repository.".into());
            }
            {
                let _one = CHANGING.lock().await;
                existing::no_target(d, &at).await?;
            }
            existing::no_remote(&place, &folder).await?;
            let branch = existing::branch(&place, &folder, args.branch.as_deref()).await?;
            Project::Existing {
                root: folder,
                branch,
            }
        }
    };
    Ok(Operation {
        d: d.clone(),
        id: args.id,
        app: args.app.trim().to_string(),
        template: args.template,
        wsl_distro: at.wsl_distro,
        project,
        target_id: uuid::Uuid::new_v4().to_string(),
        progress: tokio::sync::Mutex::new(Progress {
            next: if open {
                DeployStep::Connect
            } else {
                DeployStep::Create
            },
            job_id: None,
            request: None,
            app_id: None,
            app_made: open,
            connection: None,
            root: None,
        }),
        cancel: Mutex::default(),
    })
}

/// That the app of `args` can be opened as a new project.
async fn can_open(d: &Deploy, server: &str, args: &DeployProvisionArgs) -> Result<(), String> {
    if args.name.is_none() {
        return Err("Name the project.".into());
    }
    let app = args.app.trim();
    access::may_use(d, app).await?;
    let sync = AppToolchest::new(&d.mcp, server).app_sync_status(app).await;
    match sync.map_err(|e| scrub(&plainly(e)))?.main_head {
        Some(_) => Ok(()),
        None => Err(format!(
            "{app} has no code yet, so there is nothing to open."
        )),
    }
}

/// Stop what `user` has under way for `app`, for good: it was taken from
/// them. What is in their folder stays.
pub(super) async fn stop(d: &Deploy, user: &str, app: &str) -> Result<(), String> {
    let theirs: Vec<Arc<Operation>> = OPERATIONS
        .lock_or_recover()
        .iter()
        .filter(|((whose, _), op)| whose.as_deref() == Some(user) && op.app == app)
        .map(|(_, op)| op.clone())
        .collect();
    for op in theirs {
        op.cancel.lock_or_recover().cancel();
        let ended = tokio::time::timeout(work::ENDS_WITHIN, op.progress.lock()).await;
        let _progress = ended.map_err(|_| format!("making {app} is still ending"))?;
        let key = (op.d.user.clone(), op.id.clone());
        // Done after all: its project is known, and forgotten with the others.
        if OPERATIONS.lock_or_recover().remove(&key).is_some() {
            credentials::remove(&Place::Host, &d.data_dir, &op.target_id).await?;
        }
    }
    Ok(())
}

/// Run `op` in a task of its own: a browser that closes doesn't stop it.
async fn run(op: Arc<Operation>) -> Result<DeployProvisioned, String> {
    tokio::spawn(async move {
        let Ok(mut progress) = op.progress.try_lock() else {
            return Err("That is already under way.".to_string());
        };
        let cancel = CancellationToken::new();
        *op.cancel.lock_or_recover() = cancel.clone();
        Ok(op.go_on(&mut progress, &cancel).await)
    })
    .await
    .map_err(|e| format!("Making the app stopped: {e}"))?
}

impl Operation {
    async fn go_on(&self, p: &mut Progress, cancel: &CancellationToken) -> DeployProvisioned {
        let (outcome, error, target) = match self.steps(p, cancel).await {
            Ok(target) => (DeployOutcome::Done, None, Some(target)),
            Err(Stop::Failed(e)) => {
                let e = scrub(&e);
                log::warn!(
                    "[app-toolchest] making {} failed at {:?}: {e}",
                    self.app,
                    p.next
                );
                (DeployOutcome::Failed, Some(e), None)
            }
            Err(Stop::Cancelled) => (DeployOutcome::Cancelled, None, None),
        };
        if target.is_some() {
            OPERATIONS
                .lock_or_recover()
                .remove(&(self.d.user.clone(), self.id.clone()));
        }
        DeployProvisioned {
            outcome,
            step: target.is_none().then_some(p.next),
            error,
            app_made: p.app_made,
            root: target.is_some().then(|| p.root.clone()).flatten(),
            wsl_distro: self.wsl_distro.clone(),
            target,
        }
    }

    fn report(&self, step: DeployStep, detail: Option<String>) {
        if let Ok(scope) = self.d.scope() {
            scope.events.publish(CoreEvent::DeployProgress {
                id: self.id.clone(),
                app: self.app.clone(),
                step,
                detail,
            });
        }
    }

    /// Where the project's git runs.
    fn place(&self) -> Result<Place, String> {
        self.d.place(self.wsl_distro.as_deref())
    }

    async fn steps(
        &self,
        p: &mut Progress,
        cancel: &CancellationToken,
    ) -> Result<DeployTarget, Stop> {
        // Asked for on each run: it may have been connected again meanwhile.
        let server = self.d.server()?;
        let at = AppToolchest::new(&self.d.mcp, &server);
        loop {
            // A stop just after the server was asked for the app must still
            // reach its job, which only waiting does.
            if cancel.is_cancelled() && p.next != DeployStep::Wait {
                return Err(Stop::Cancelled);
            }
            self.report(p.next, None);
            // Each time: a permission can be withdrawn meanwhile.
            let held = access::held(&self.d)?;
            if !matches!(p.next, DeployStep::Create | DeployStep::Wait) {
                access::may_use(&self.d, &self.app).await?;
            }
            p.next = match p.next {
                DeployStep::Create => {
                    match held {
                        Some(user) => self.create_owned(&at, p, user).await?,
                        None => p.job_id = Some(self.create(&at, None).await?.job_id),
                    }
                    DeployStep::Wait
                }
                DeployStep::Wait => {
                    self.wait(&at, p, cancel).await?;
                    DeployStep::Connect
                }
                DeployStep::Connect => {
                    tokio::select! {
                        done = takeover::finish_first(&self.d, &self.app) => done?,
                        () = cancel.cancelled() => return Err(Stop::Cancelled),
                    }
                    let connection = at.app_connect(&self.app, false).await?;
                    credentials::hide_connection(&connection);
                    p.connection = Some(connection);
                    DeployStep::Repository
                }
                DeployStep::Repository => {
                    let connection = p.connection.as_ref().ok_or_else(no_connection)?;
                    p.root = Some(self.repository(connection, cancel).await?);
                    DeployStep::Save
                }
                DeployStep::Save => return self.save(&at, &server, p).await,
            };
        }
    }

    async fn create(
        &self,
        at: &AppToolchest<'_>,
        request: Option<&str>,
    ) -> Result<JobStarted, ClientError> {
        let empty = matches!(self.project, Project::Existing { .. });
        at.apps_create(&self.app, &self.template, empty, request)
            .await
    }

    /// Ask for an app that will be `user`'s, whose place among theirs is
    /// kept first. It is known by the request that made it: one that has its
    /// name may be anybody's.
    async fn create_owned(
        &self,
        at: &AppToolchest<'_>,
        p: &mut Progress,
        user: &str,
    ) -> Result<(), Stop> {
        // The last answer never came: that request may have made it.
        if let Some(request) = &p.request {
            p.app_id = access::settle(&self.d, at, request).await?;
            if p.app_id.is_some() {
                return Ok(());
            }
            p.request = None;
        }
        access::ready(&self.d).await?;
        let claim = access::claim(&self.d, user, &self.app).await?;
        let failed = match self.create(at, Some(&claim.0)).await {
            Ok(JobStarted {
                app_id: Some(id),
                job_id,
                ..
            }) => {
                // First, so that a retry finds the app if this isn't saved.
                p.request = Some(claim.0.clone());
                access::own(&self.d, &claim.0, &id)?;
                p.app_id = Some(id);
                p.job_id = Some(job_id);
                return Ok(());
            }
            Ok(_) => ClientError::Unreadable("apps_create"),
            Err(e @ (ClientError::Refused(_) | ClientError::SignIn)) => {
                access::refused(&self.d, &claim)?;
                return Err(e.into());
            }
            Err(e) => e,
        };
        p.request = Some(claim.0.clone());
        match access::settle(&self.d, at, &claim.0).await {
            Ok(Some(id)) => {
                p.app_id = Some(id);
                Ok(())
            }
            Ok(None) => {
                p.request = None;
                Err(failed.into())
            }
            // Its place stays kept until somebody knows.
            Err(_) => Err(failed.into()),
        }
    }

    /// Wait for an app whose job nobody knows, by its own state.
    async fn wait_for_app(
        &self,
        at: &AppToolchest<'_>,
        p: &mut Progress,
        app_id: &str,
        cancel: &CancellationToken,
    ) -> Result<(), Stop> {
        loop {
            let found = at.lookup_app(app_id).await?;
            match found.result.as_str() {
                "gone" => {
                    self.start_over(at, p).await;
                    return Err(Stop::Failed(COULDNT_SET_UP.into()));
                }
                "no_access" => return Err(Stop::Failed(access::no_access(&self.app))),
                _ => {}
            }
            p.app_made = true;
            match found.status.as_str() {
                "creating" => {}
                "error" => return Err(Stop::Failed(COULDNT_SET_UP.into())),
                _ => return Ok(()),
            }
            tokio::select! {
                () = tokio::time::sleep(APP_PAUSE) => {}
                () = cancel.cancelled() => return Err(Stop::Cancelled),
            }
        }
    }

    /// Wait for the app to be set up. One that wasn't is gone from the
    /// server, so the next run asks for it again.
    async fn wait(
        &self,
        at: &AppToolchest<'_>,
        p: &mut Progress,
        cancel: &CancellationToken,
    ) -> Result<(), Stop> {
        let job_id = match (&p.job_id, p.app_id.clone()) {
            (Some(job), _) => job.clone(),
            (None, Some(app)) => return self.wait_for_app(at, p, &app, cancel).await,
            (None, None) => String::new(),
        };
        let mut said = None;
        let progress = |job: &Job| {
            if job.step != said {
                said.clone_from(&job.step);
                self.report(DeployStep::Wait, job.step.clone());
            }
        };
        let ended = tokio::select! {
            ended = at.wait_for_job(&job_id, progress) => Some(ended),
            () = cancel.cancelled() => None,
        };
        let stopped = ended.is_none();
        let ended = match ended {
            Some(ended) => ended,
            None => {
                match at.job_cancel(&job_id).await {
                    // It ended just before: waiting for it says how.
                    Ok(_) | Err(ClientError::Refused(_)) => {}
                    Err(e) => return Err(e.into()),
                }
                tokio::time::timeout(CANCEL_WAIT, at.wait_for_job(&job_id, |_| {}))
                    .await
                    .map_err(|_| {
                        "App Toolchest is still stopping. Try again in a moment.".to_string()
                    })?
            }
        };
        let job = match ended {
            Ok(job) => job,
            // The server doesn't know the job: there is nothing to go on with.
            Err(ClientError::Refused(why)) => {
                if let Some(app) = p.app_id.clone() {
                    p.job_id = None;
                    return self.wait_for_app(at, p, &app, cancel).await;
                }
                self.start_over(at, p).await;
                return Err(Stop::Failed(why));
            }
            Err(e) => return Err(e.into()),
        };
        if job.succeeded() {
            p.app_made = true;
            p.job_id = None;
            if stopped {
                // Finished before the stop reached it.
                p.next = DeployStep::Connect;
                return Err(Stop::Cancelled);
            }
            return Ok(());
        }
        self.start_over(at, p).await;
        if stopped || job.status == "cancelled" {
            return Err(Stop::Cancelled);
        }
        Err(Stop::Failed(
            job.error.unwrap_or_else(|| COULDNT_SET_UP.to_string()),
        ))
    }

    async fn start_over(&self, at: &AppToolchest<'_>, p: &mut Progress) {
        if let (Some(request), Some(app)) = (p.request.take(), p.app_id.take()) {
            access::gave_up(&self.d, at, &request, &app).await;
        }
        p.job_id = None;
        p.next = DeployStep::Create;
    }

    /// Give the project the app's repository; the project's folder.
    async fn repository(
        &self,
        c: &AppConnection,
        cancel: &CancellationToken,
    ) -> Result<String, Stop> {
        let (place, data) = (&self.place()?, &self.d.data_dir);
        let access = credentials::save(
            place,
            data,
            &self.target_id,
            c,
            self.d.connection()?.own_ca(),
        )
        .await?;
        let done = match &self.project {
            Project::New { parent, name } if matches!(place, Place::Held(_)) => {
                let into = (parent.as_str(), name.as_str());
                sandboxed_git::clone(place, data, &c.git_url, &access, into, cancel).await
            }
            Project::New { parent, name } => {
                git::clone_with_config(
                    place,
                    &c.git_url,
                    (parent, name),
                    credentials::REMOTE,
                    &credentials::settings(&c.git_url, &access),
                    cancel,
                )
                .await
            }
            Project::Existing { root, .. } => {
                match credentials::set_remote(place, root, &c.git_url, None).await {
                    Ok(()) => credentials::configure(place, root, &c.git_url, &access)
                        .await
                        .map(|()| root.clone()),
                    Err(e) => Err(e),
                }
            }
        };
        match done {
            Ok(root) => Ok(root),
            Err(e) => {
                // The next run writes it again.
                if let Err(e) = credentials::remove(place, data, &self.target_id).await {
                    log::warn!("[app-toolchest] {e}");
                }
                if cancel.is_cancelled() {
                    return Err(Stop::Cancelled);
                }
                Err(Stop::Failed(e))
            }
        }
    }

    /// Take back what a given-up operation did to the project: it got as far
    /// as the repository, and was never remembered.
    async fn undo(&self, p: &Progress) {
        let (Some(root), Some(c)) = (&p.root, &p.connection) else {
            return;
        };
        let url = &c.git_url;
        let place = &match self.place() {
            Ok(place) => place,
            Err(e) => return log::warn!("[app-toolchest] {root} was left as it is: {e}"),
        };
        let undone = match &self.project {
            // A clone nobody has worked in: all of it is on the server.
            Project::New { .. } => match git::status_in(place, root).await {
                Ok(Some(s)) if s.changed == 0 && s.untracked == 0 => match place {
                    Place::Held(_) => sandboxed_git::remove(place, root).await,
                    _ => std::fs::remove_dir_all(place.host_path(root))
                        .map_err(|e| format!("Couldn't delete {root}: {e}")),
                },
                _ => Err(format!("{root} was left as it is")),
            },
            Project::Existing { .. } => match credentials::remove_remote(place, root, url).await {
                Ok(()) => credentials::unconfigure(place, root, url).await,
                Err(e) => Err(e),
            },
        };
        let forgotten = credentials::remove(place, &self.d.data_dir, &self.target_id).await;
        for e in [undone.err(), forgotten.err()].into_iter().flatten() {
            log::warn!("[app-toolchest] {}", scrub(&e));
        }
    }

    async fn save(
        &self,
        at: &AppToolchest<'_>,
        server: &str,
        p: &Progress,
    ) -> Result<DeployTarget, Stop> {
        let connection = p.connection.as_ref().ok_or_else(no_connection)?;
        let root = p.root.as_deref().unwrap_or_default();
        let dir = repo_dir(&self.place()?, root)
            .await?
            .ok_or_else(|| "The project's git repository is gone.".to_string())?;
        let branch = match &self.project {
            Project::New { .. } => None,
            Project::Existing { branch, .. } => branch.clone(),
        };
        // Only for show, and asked for again later.
        let status = at.app_status(&self.app).await.ok();
        let target = DeployTarget {
            id: self.target_id.clone(),
            repo_dir: dir,
            wsl_distro: self.wsl_distro.clone(),
            server_id: server.to_string(),
            app: self.app.clone(),
            template: match status.as_ref().and_then(|s| s.template.clone()) {
                Some(template) if self.template.is_empty() => template,
                _ => self.template.clone(),
            },
            git_url: connection.git_url.clone(),
            preview_url: status.as_ref().and_then(|s| s.preview_url.clone()),
            live_url: status.and_then(|s| s.live_url),
            branch: branch.unwrap_or_else(|| MAIN.to_string()),
            created_at: chrono::Utc::now().to_rfc3339(),
            toolchest_id: self.d.connection()?.toolchest_id().map(str::to_string),
        };
        self.d.scope()?.db.put_deploy_target(&target)?;
        Ok(target)
    }
}

fn no_connection() -> String {
    "App Toolchest gave no git access.".to_string()
}
