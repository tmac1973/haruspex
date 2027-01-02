//! What an agent may do to a project's app without a question. The preview is
//! its to work on; the live site and its data change only with the user's yes.
//!
//! On a server with users it also keeps each person's agent to their own apps
//! ([`DeployHost::check`]), as `access` does for the deploy commands.
//!
//! The catalog entry says which tools have a rule (`alwaysAskTools`,
//! `projectTools`); core asks, and this says about what.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use haruspex_core::db::{DeployTarget, InstanceDb, UserDb};
use haruspex_core::prompts::{DeployNote, PushBy};
use haruspex_core::scope::UserScopes;
use haruspex_core::sync_util::LockExt;
use haruspex_core::tools::deploy::{
    user_tool, DeployCaller, DeployHost, DeployRule, PushAnswer, PushRequest, UserTool,
};
use haruspex_core::tools::mcp::access::server_usable;
use haruspex_core::tools::mcp::{McpToolInfo, McpToolPolicy};
use serde_json::{json, Value};

use super::access;
use super::client::{text_of, AppToolchest};
use super::credentials::without_user;
use super::push::{self, Push, Pushes};
use super::targets::{self, Deploy};
use super::types::AppStatus;
use super::upload;
use super::work;
use crate::code::git::{self, Place};
use crate::mcp::McpSupervisor;

/// How long a turn's start waits for the app's state.
const NOTE_WAIT: Duration = Duration::from_secs(3);
/// How long a question's facts may take, before it is asked without them.
const FACTS_WAIT: Duration = Duration::from_secs(15);
const GIT_WAIT: Duration = Duration::from_secs(10);

const AUTO_APPROVE: &str = "codeAutoApprove";

const TOUCHES: &str =
    "changes pb_migrations or pb_hooks, which reaches the live site's data: it shares the preview's";
const MAY_TOUCH: &str =
    "may push a database change, which would reach the live site's data: it shares the preview's";
const NOT_ITS_APP: &str = "This project doesn't deploy to that app.";
const EXEC_LIVE: &str =
    "The app is published, and its container also holds the live site's files and data.";
const RESTART: &str = "The live site may share the preview's data, and a restart applies waiting \
     migrations to it.";

pub struct DeployRules {
    /// What the deploy commands run over, for nobody in particular.
    deploy: Deploy,
    scopes: UserScopes,
    mcp: McpSupervisor,
    /// The jobs each session's own calls started: the ones it may stop.
    jobs: Mutex<HashMap<String, HashSet<String>>>,
    /// The jobs each server user's calls started: the ones they may read.
    users_jobs: Mutex<HashMap<String, HashSet<String>>>,
}

impl DeployRules {
    pub fn new(deploy: Deploy) -> Self {
        Self {
            scopes: deploy.scopes.clone(),
            mcp: deploy.mcp.clone(),
            deploy,
            jobs: Mutex::default(),
            users_jobs: Mutex::default(),
        }
    }

    fn deploy(&self, caller: &DeployCaller) -> Deploy {
        Deploy {
            user: caller.user_id.clone(),
            ..self.deploy.clone()
        }
    }

    /// Whether `info` is a tool of the App Toolchest connection.
    fn is_ours(&self, info: &McpToolInfo) -> bool {
        super::saved_connection(self.scopes.instance()).is_some_and(|c| c.id == info.server_id)
    }

    /// That a held user may call `info` with `args`.
    async fn may_call(&self, d: &Deploy, info: &McpToolInfo, args: &Value) -> Result<(), String> {
        let Some(user) = access::held(d)? else {
            return Ok(());
        };
        let tool = &info.tool_name;
        match user_tool(tool) {
            None => Err(format!("Only an admin may use {tool}.")),
            Some(UserTool::Anyone | UserTool::AppList) => Ok(()),
            Some(UserTool::OwnApp) => within(access::agent_may_use(d, app_of(args)?)).await,
            Some(UserTool::OwnJob) => {
                let job = args.get("job_id").and_then(Value::as_str);
                let job = job.ok_or("The argument job_id is missing.")?;
                let jobs = self.users_jobs.lock_or_recover();
                match jobs.get(user).is_some_and(|own| own.contains(job)) {
                    true => Ok(()),
                    false => Err(format!("You started no job {job}.")),
                }
            }
        }
    }

    /// The caller's tables. None for one who may not deploy.
    fn db(&self, caller: &DeployCaller) -> Option<UserDb> {
        access::may_deploy(&self.deploy(caller)).ok()?;
        Some(self.scopes.get(caller.user_id.as_deref()).ok()?.db)
    }

    async fn target(&self, caller: &DeployCaller) -> Option<DeployTarget> {
        let at = caller.at.as_ref()?;
        let d = self.deploy(caller);
        access::may_deploy(&d).ok()?;
        let found = d.target_at(at).await;
        found.unwrap_or_else(|e| {
            log::warn!("[app-toolchest] a project's app can't be looked up: {e}");
            None
        })
    }

    /// Whether nothing was ever pushed to `app`.
    async fn waits_for_first_push(&self, server: &str, app: &str) -> bool {
        let server = AppToolchest::new(&self.mcp, server);
        let sync = tokio::time::timeout(NOTE_WAIT, server.app_sync_status(app)).await;
        matches!(sync, Ok(Ok(sync)) if sync.state == "waiting_for_first_push")
    }

    async fn promote(&self, info: &McpToolInfo, args: &Value) -> Result<DeployRule, String> {
        let app = app_of(args)?;
        let commit = match args.get("ref").and_then(Value::as_str).map(str::trim) {
            None | Some("" | "main") => {
                let server = AppToolchest::new(&self.mcp, &info.server_id);
                let sync = within(server.app_sync_status(app)).await?;
                sync.main_head.ok_or("Nothing was pushed to main yet.")?
            }
            Some(id) if is_commit(id) => id.to_string(),
            Some(other) => {
                return Err(format!(
                    "The user approves one exact commit, so '{other}' can't be published. Pass a \
                     full commit id as ref, or leave ref out for main."
                ))
            }
        };
        let server = AppToolchest::new(&self.mcp, &info.server_id);
        let status = within(server.app_status(app)).await.ok();
        let to = match status.and_then(|s| s.live_url) {
            Some(url) => format!(" to {url}"),
            None => String::new(),
        };
        let mut args = args.clone();
        args["ref"] = json!(commit);
        Ok(DeployRule::Ask {
            why: Some(format!(
                "This publishes commit {} of {app}{to}.",
                short(&commit)
            )),
            args,
        })
    }

    async fn rollback(&self, info: &McpToolInfo, args: &Value) -> Result<DeployRule, String> {
        let app = app_of(args)?;
        let server = AppToolchest::new(&self.mcp, &info.server_id);
        let past = within(server.app_promotions(app)).await?.promotions;
        let asked = args.get("promotion_id").filter(|id| !id.is_null());
        let to = match asked {
            Some(id) => past.iter().find(|p| Some(p.id) == id.as_i64()),
            None => {
                let live = past.iter().find(|p| p.status == "live").map(|p| &p.commit);
                past.iter()
                    .find(|p| p.status == "superseded" && Some(&p.commit) != live)
            }
        };
        let mut args = args.clone();
        let why = match (to, asked) {
            (Some(to), _) => {
                args["promotion_id"] = json!(to.id);
                format!(
                    "This puts {app} back to commit {}. Its data stays as it is.",
                    short(&to.commit)
                )
            }
            // An older one than the server listed: it knows.
            (None, Some(_)) => format!("This puts {app} back to an earlier version."),
            (None, None) => {
                return Err("There is no earlier published version to go back to.".into())
            }
        };
        Ok(DeployRule::Ask {
            why: Some(why),
            args,
        })
    }

    /// The app the caller's project deploys to, when `args` names it.
    async fn own_target(
        &self,
        info: &McpToolInfo,
        args: &Value,
        caller: &DeployCaller,
    ) -> Option<DeployTarget> {
        let app = args.get("app").and_then(Value::as_str);
        let target = self.target(caller).await?;
        (target.server_id == info.server_id && Some(target.app.as_str()) == app).then_some(target)
    }

    /// A command in the container of the project's app runs as one on this
    /// computer does, with "Auto-approve commands" on. Only until the app is
    /// published: preview and live share the container.
    async fn exec(&self, info: &McpToolInfo, args: &Value, caller: &DeployCaller) -> DeployRule {
        let ask = |why: Option<&str>| DeployRule::Ask {
            why: why.map(str::to_string),
            args: args.clone(),
        };
        let Some(target) = self.own_target(info, args, caller).await else {
            return ask(Some(NOT_ITS_APP));
        };
        if !auto_approves(self.scopes.instance()) {
            return ask(None);
        }
        match status(&self.deploy, &target, FACTS_WAIT).await {
            Some(s) if s.live_commit.is_none() => DeployRule::Run,
            Some(_) => ask(Some(EXEC_LIVE)),
            None => ask(None),
        }
    }

    async fn project_tool(
        &self,
        info: &McpToolInfo,
        args: &Value,
        caller: &DeployCaller,
    ) -> DeployRule {
        let ask = |why: Option<&str>| DeployRule::Ask {
            why: why.map(str::to_string),
            args: args.clone(),
        };
        if info.tool_name == "job_cancel" {
            let job = args.get("job_id").and_then(Value::as_str);
            let jobs = self.jobs.lock_or_recover();
            let own = jobs.get(&caller.session_id);
            return match (job, own) {
                (Some(job), Some(own)) if own.contains(job) => DeployRule::Run,
                _ => ask(Some("This session didn't start that job.")),
            };
        }
        let Some(target) = self.own_target(info, args, caller).await else {
            return ask(Some(NOT_ITS_APP));
        };
        if info.tool_name == "app_restart" && shares_live_data(&self.deploy, &target).await {
            return ask(Some(RESTART));
        }
        DeployRule::Run
    }

    /// Why `push`, run from `root`, needs a question.
    async fn about(&self, place: &Place, root: &str, push: &Push, db: &UserDb) -> Option<String> {
        let dir =
            push.dirs
                .iter()
                .fold(root.to_string(), |at, dir| match is_absolute(place, dir) {
                    true => dir.clone(),
                    false => place.join(&at, dir),
                });
        let ours = |url: &str| {
            let all = db.deploy_targets().unwrap_or_default();
            all.into_iter().find(|t| same_repo(url, &t.git_url))
        };
        let (target, clear) = match goes_to(place, &dir, push.remote.as_deref()).await {
            Some(remote) => {
                let target = remote.urls.iter().find_map(|url| ours(url))?;
                (target, !remote.pushes_more)
            }
            // Its own app, when it has one.
            None => {
                let at = haruspex_core::db::types::CodeLocation {
                    wsl_distro: match place {
                        Place::Wsl(distro) => Some(distro.clone()),
                        Place::Host | Place::Held(_) => None,
                    },
                    root: root.to_string(),
                };
                (targets::of_folder(place, db, &at).await.ok()??, false)
            }
        };
        if !shares_live_data(&self.deploy, &target).await {
            return None;
        }
        if !clear {
            return Some(MAY_TOUCH.into());
        }
        let server = AppToolchest::new(&self.mcp, &target.server_id);
        let head = within(server.app_sync_status(&target.app)).await;
        let Some(head) = head.ok().and_then(|s| s.main_head).filter(|h| is_commit(h)) else {
            return Some(MAY_TOUCH.into());
        };
        let current = ["HEAD".to_string()];
        let sources = match push.sources.is_empty() {
            true => &current[..],
            false => &push.sources[..],
        };
        for source in sources {
            match changes_data(place, &dir, &head, source).await {
                Some(false) => {}
                Some(true) => return Some(TOUCHES.into()),
                None => return Some(MAY_TOUCH.into()),
            }
        }
        None
    }
}

#[async_trait]
impl DeployHost for DeployRules {
    async fn note(&self, caller: &DeployCaller) -> Option<DeployNote> {
        let target = self.target(caller).await?;
        let connected = super::saved_connection(self.scopes.instance())?.id;
        let at = caller.at.as_ref()?;
        let d = self.deploy(caller);
        let held = access::held(&d).ok()?.is_some();
        if held {
            // Its app may be someone else's by now, or a new one of its name.
            let theirs = tokio::time::timeout(NOTE_WAIT, access::may_use(&d, &target.app));
            theirs.await.ok()?.ok()?;
        }
        let place = d.place(at.wsl_distro.as_deref()).ok()?;
        let linked = git::locate(&place, &at.root).await.ok().flatten();
        let linked_worktree = linked
            .is_some_and(|(_, common, own)| place.canonical(&common) != place.canonical(&own));
        let status = status(&self.deploy, &target, NOTE_WAIT).await;
        let waiting = match &status {
            Some(s) if s.preview_commit.is_none() => {
                self.waits_for_first_push(&connected, &target.app).await
            }
            _ => false,
        };
        let said = |read: fn(&AppStatus) -> Option<String>| status.as_ref().and_then(read);
        Some(DeployNote {
            server_id: connected,
            template: said(|s| s.template.clone()).unwrap_or(target.template),
            preview_url: said(|s| s.preview_url.clone()).or(target.preview_url),
            live_url: said(|s| s.live_url.clone()).or(target.live_url),
            // Not known: told as if it did.
            shares_live_data: status.as_ref().is_none_or(AppStatus::shares_live_data),
            app: target.app,
            branch: target.branch,
            linked_worktree,
            waiting,
            push: if held { PushBy::Tool } else { PushBy::Git },
        })
    }

    async fn check(
        &self,
        info: &McpToolInfo,
        args: &Value,
        caller: &DeployCaller,
    ) -> Result<(), String> {
        let (db, user) = (self.scopes.instance(), caller.user_id.as_deref());
        if !access::is_held(db, user)? {
            return Ok(());
        }
        if self.is_ours(info) {
            return self.may_call(&self.deploy(caller), info, args).await;
        }
        // Any other server an admin stopped sharing since the turn began.
        let own = self.scopes.get(user)?.db;
        match server_usable(db, user, &own, &info.server_id) {
            true => Ok(()),
            false => Err("That MCP server isn't shared with you.".into()),
        }
    }

    /// `apps_list` names every app Haruspex may use, whoever's it is.
    fn answer(
        &self,
        info: &McpToolInfo,
        answer: (Value, Option<Value>),
        caller: &DeployCaller,
    ) -> (Value, Option<Value>) {
        let held = access::is_held(self.scopes.instance(), caller.user_id.as_deref());
        let everyones = user_tool(&info.tool_name) == Some(UserTool::AppList);
        if !everyones || held == Ok(false) || !self.is_ours(info) {
            return answer;
        }
        let said = access::own_apps(&self.deploy(caller), &text_of(&answer.0))
            .unwrap_or_else(|e| format!("Your apps can't be listed: {e}"));
        (json!([{ "type": "text", "text": said }]), None)
    }

    async fn rule(
        &self,
        info: &McpToolInfo,
        args: &Value,
        caller: &DeployCaller,
    ) -> Result<DeployRule, String> {
        match (info.policy, info.tool_name.as_str()) {
            (McpToolPolicy::AlwaysAsk, "app_promote") => self.promote(info, args).await,
            (McpToolPolicy::AlwaysAsk, "app_rollback") => self.rollback(info, args).await,
            (McpToolPolicy::AlwaysAsk, "app_exec") => Ok(self.exec(info, args, caller).await),
            (McpToolPolicy::Project, _) => Ok(self.project_tool(info, args, caller).await),
            _ => Ok(DeployRule::Ask {
                why: None,
                args: args.clone(),
            }),
        }
    }

    /// Remember a job the call started. A tool that only reads can name
    /// anyone's.
    fn finished(&self, info: &McpToolInfo, content: &Value, caller: &DeployCaller) {
        if info.policy == McpToolPolicy::Usual || info.tool_name == "job_cancel" {
            return;
        }
        let answer: Option<Value> = serde_json::from_str(&text_of(content)).ok();
        let job = answer.as_ref().and_then(|a| a.get("job_id")?.as_str());
        if let Some(job) = job {
            if let Some(user) = &caller.user_id {
                let mut jobs = self.users_jobs.lock_or_recover();
                let own = jobs.entry(user.clone()).or_default();
                own.insert(job.to_string());
                if let Some(app) = answer.as_ref().and_then(|a| a.get("app")?.as_str()) {
                    work::started(user, app, job);
                }
            }
            let mut jobs = self.jobs.lock_or_recover();
            let own = jobs.entry(caller.session_id.clone()).or_default();
            own.insert(job.to_string());
        }
    }

    async fn push(
        &self,
        request: PushRequest,
        caller: &DeployCaller,
    ) -> Result<PushAnswer, String> {
        upload::for_agent(&self.deploy(caller), request, caller).await
    }

    async fn push_question(&self, command: &str, caller: &DeployCaller) -> Option<String> {
        let at = caller.at.as_ref()?;
        let powershell = cfg!(windows) && at.wsl_distro.is_none();
        let pushes = push::read(command, powershell);
        match pushes {
            Pushes::None => None,
            Pushes::Unclear => {
                let target = self.target(caller).await?;
                let shares = shares_live_data(&self.deploy, &target).await;
                shares.then(|| MAY_TOUCH.to_string())
            }
            Pushes::Clear(pushes) => {
                let db = self.db(caller)?;
                let place = self.deploy(caller).place(at.wsl_distro.as_deref()).ok()?;
                for push in &pushes {
                    if let Some(why) = self.about(&place, &at.root, push, &db).await {
                        return Some(why);
                    }
                }
                None
            }
        }
    }
}

/// Settings → Code → Auto-approve commands.
fn auto_approves(db: &InstanceDb) -> bool {
    let section = haruspex_core::settings::section_for_app_key(AUTO_APPROVE);
    let saved = haruspex_core::settings::get_section_value(db, section);
    let saved = saved.ok().flatten();
    saved.and_then(|s| s.get(AUTO_APPROVE)?.as_bool()) == Some(true)
}

/// The app's state, from the server it was made on.
async fn status(d: &Deploy, target: &DeployTarget, wait: Duration) -> Option<AppStatus> {
    let connected = d.server().ok().filter(|id| *id == target.server_id)?;
    let server = AppToolchest::new(&d.mcp, &connected);
    tokio::time::timeout(wait, server.app_status(&target.app))
        .await
        .ok()?
        .ok()
}

/// Whether a change to the preview's data may reach a live site.
async fn shares_live_data(d: &Deploy, target: &DeployTarget) -> bool {
    let status = status(d, target, FACTS_WAIT).await;
    status.is_none_or(|s| s.shares_live_data())
}

/// Why pushing `commit` of the repository at `dir` over `head` needs a
/// question.
pub(super) async fn question(
    d: &Deploy,
    target: &DeployTarget,
    (place, dir): (&Place, &str),
    head: Option<&str>,
    commit: &str,
) -> Option<&'static str> {
    if !shares_live_data(d, target).await {
        return None;
    }
    let changes = match head {
        Some(head) => changes_data(place, dir, head, commit).await,
        None => None,
    };
    match changes {
        Some(false) => None,
        Some(true) => Some(TOUCHES),
        None => Some(MAY_TOUCH),
    }
}

/// A call's answer, or that it took too long.
async fn within<T, E: Into<String>>(
    call: impl std::future::Future<Output = Result<T, E>>,
) -> Result<T, String> {
    match tokio::time::timeout(FACTS_WAIT, call).await {
        Ok(answer) => answer.map_err(Into::into),
        Err(_) => Err("App Toolchest took too long to answer.".into()),
    }
}

fn app_of(args: &Value) -> Result<&str, String> {
    let app = args.get("app").and_then(Value::as_str);
    app.ok_or_else(|| "The argument app is missing.".to_string())
}

pub(super) fn is_commit(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.chars().all(|c| c.is_ascii_hexdigit())
}

fn short(commit: &str) -> &str {
    commit.get(..10).unwrap_or(commit)
}

fn is_absolute(place: &Place, dir: &str) -> bool {
    match place {
        Place::Wsl(_) => dir.starts_with('/'),
        Place::Host | Place::Held(_) => Path::new(dir).is_absolute(),
    }
}

/// Whether two addresses name one repository. The host isn't compared: the
/// same server answers to more than one.
fn same_repo(a: &str, b: &str) -> bool {
    let path = |url: &str| {
        let url = url::Url::parse(&without_user(url)).ok()?;
        let path = url.path().trim_end_matches('/');
        Some(path.strip_suffix(".git").unwrap_or(path).to_string())
    };
    a == b || path(a).is_some_and(|a| Some(a) == path(b))
}

/// Where a push goes.
struct Remote {
    urls: Vec<String>,
    /// The repository's settings push more than the named branch.
    pushes_more: bool,
}

/// Where a push from `dir` to `remote` goes; None when git doesn't say.
async fn goes_to(place: &Place, dir: &str, remote: Option<&str>) -> Option<Remote> {
    let git = |args: Vec<String>| async move {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = git::run(place, dir, &args, GIT_WAIT, false).await.ok()?;
        out.ok.then(|| out.stdout.trim().to_string())
    };
    let own = |args: &[&str]| args.iter().map(|a| a.to_string()).collect::<Vec<_>>();
    let config = |key: String| git(vec!["config".into(), "--get".into(), key]);
    git(own(&["rev-parse", "--git-dir"])).await?;
    let remotes = git(own(&["remote"])).await?;
    let remotes: Vec<&str> = remotes.lines().collect();
    let name = match remote {
        Some(name) => name.to_string(),
        None => {
            let branch = git(own(&["symbolic-ref", "--short", "-q", "HEAD"])).await;
            let mut keys = vec!["remote.pushDefault".to_string()];
            if let Some(branch) = branch {
                keys.insert(0, format!("branch.{branch}.pushRemote"));
                keys.push(format!("branch.{branch}.remote"));
            }
            let mut set = None;
            for key in keys {
                set = config(key).await;
                if set.is_some() {
                    break;
                }
            }
            match (set, remotes.as_slice()) {
                (Some(set), _) => set,
                (None, [only]) => only.to_string(),
                (None, _) => "origin".into(),
            }
        }
    };
    if !remotes.contains(&name.as_str()) {
        // An address, as git rewrites it (`url.<base>.insteadOf`).
        let real = git(own(&["ls-remote", "--get-url", &name])).await;
        return Some(Remote {
            urls: [Some(name), real].into_iter().flatten().collect(),
            pushes_more: false,
        });
    }
    let urls = git(own(&["remote", "get-url", "--push", "--all", &name])).await?;
    let refspecs = config(format!("remote.{name}.push")).await.is_some();
    let mirror = config(format!("remote.{name}.mirror")).await.is_some();
    let matching = config("push.default".into()).await.as_deref() == Some("matching");
    Some(Remote {
        urls: urls.lines().map(str::to_string).collect(),
        pushes_more: mirror || refspecs || matching,
    })
}

/// Whether pushing `source` over `head` changes the database's files, in any
/// commit it adds or in the end; None when git can't say.
async fn changes_data(place: &Place, dir: &str, head: &str, source: &str) -> Option<bool> {
    let names = |args: Vec<String>| async move {
        let mut args: Vec<&str> = args.iter().map(String::as_str).collect();
        args.extend(["--", ":(top)pb_migrations", ":(top)pb_hooks"]);
        let out = git::run(place, dir, &args, GIT_WAIT, false).await.ok()?;
        out.ok.then(|| !out.stdout.trim().is_empty())
    };
    let own = |args: &[&str]| args.iter().map(|a| a.to_string()).collect::<Vec<_>>();
    let range = format!("{head}..{source}");
    let added = names(own(&["log", "-m", "--format=", "--name-only", &range])).await?;
    let ends = names(own(&["diff", "--name-only", head, source])).await?;
    Some(added || ends)
}
