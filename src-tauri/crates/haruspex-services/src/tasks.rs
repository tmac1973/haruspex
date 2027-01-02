//! Background tasks: long work a Chat conversation or a Code session started
//! that runs on after the turn (a video render, or a
//! generation job), with its progress, its result, and whether its owner has
//! heard how it ended.
//!
//! Rust holds the records so every window sees the same list and nothing is
//! lost on a reload: each task is a row in `background_tasks`, kept in memory
//! here, and every change goes out as a `task://changed` event. Progress
//! (percent, ETA, phase, queue position) is memory-only.
//!
//! A task is followed either here (`TaskFollower::Rust`: the video module's
//! renders) or by the main window (`Frontend`: phase 06's
//! generation runner, through `task_update`). At launch a Rust task that was
//! still running has died with the app, so it ends as failed, and its owner
//! hears about it.
//!
//! Every task is its user's: saved in their tables, and seen, stopped and
//! heard about only through a handle for them ([`BackgroundTasks::for_user`]).

use crate::sync_util::LockExt;
use haruspex_core::scope::UserScopes;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Ended tasks are kept this long, then pruned at launch.
pub const KEEP_ENDED: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Progress events at most this often per task.
const PROGRESS_EVERY: Duration = Duration::from_millis(500);

/// What a Rust task that was running when the app closed ends with.
pub const ENDED_WITH_APP: &str = "Ended when the app closed.";

pub use crate::db::types::{BackgroundTask, TaskFollower, TaskKind, TaskState};

/// The fields `task_update` may change. Unset ones are left alone.
#[derive(Clone, Debug, Default, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase", default)]
pub struct TaskPatch {
    pub state: Option<TaskState>,
    pub percent: Option<f64>,
    pub eta_secs: Option<f64>,
    pub phase: Option<String>,
    pub queue_position: Option<u32>,
    #[ts(type = "unknown")]
    pub handle: Option<serde_json::Value>,
    #[ts(type = "unknown")]
    pub result: Option<serde_json::Value>,
    pub error: Option<String>,
    pub log_tail: Option<String>,
}

impl TaskPatch {
    /// Only progress: kept in memory and sent out, not written to the database.
    fn progress_only(&self) -> bool {
        self.state.is_none()
            && self.handle.is_none()
            && self.result.is_none()
            && self.error.is_none()
            && self.log_tail.is_none()
    }

    fn apply(self, t: &mut BackgroundTask, now_ms: u64) {
        if let Some(p) = self.percent {
            t.percent = Some(p);
        }
        if let Some(e) = self.eta_secs {
            t.eta_secs = Some(e);
        }
        if let Some(p) = self.phase {
            t.phase = Some(p);
        }
        if let Some(q) = self.queue_position {
            t.queue_position = Some(q);
        }
        if let Some(h) = self.handle {
            t.handle = Some(h);
        }
        if let Some(r) = self.result {
            t.result = Some(r);
        }
        if let Some(e) = self.error {
            t.error = Some(e);
        }
        if let Some(l) = self.log_tail {
            t.log_tail = Some(l);
        }
        if let Some(s) = self.state {
            t.state = s;
            if s.ended() {
                t.ended_ms.get_or_insert(now_ms);
                t.eta_secs = None;
                t.queue_position = None;
                if s == TaskState::Done {
                    t.percent = Some(100.0);
                }
            }
        }
    }
}

/// Where in a task's spec the policy of the turn that started it is kept:
/// what its notice turn may do (`host_tools::task_notices`).
pub const TURN_POLICY_KEY: &str = "turnPolicy";

/// The turn that started a task, as its notice turn is held to it: the tools
/// it could not use, where its commands ran, and the tools it was held to (a
/// guest's).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnPolicy {
    pub denied_tools: Vec<String>,
    pub reach: SavedReach,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowlist: Option<Vec<String>>,
}

/// [`haruspex_core::agent::CommandReach`], as a task's spec keeps it.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SavedReach {
    Own,
    Confined(Vec<std::path::PathBuf>),
    /// Also the default policy's: no commands.
    #[default]
    Denied,
}

impl TurnPolicy {
    /// The running tool call's turn's, or none outside a tool call.
    pub fn current() -> Option<Self> {
        use haruspex_core::agent::{iteration as call, CommandReach};
        call::current_tool_call_id()?;
        let mut denied_tools: Vec<String> = call::current_denied_tools().into_iter().collect();
        denied_tools.sort();
        let reach = match call::current_command_reach() {
            CommandReach::Own => SavedReach::Own,
            CommandReach::Confined(folders) => SavedReach::Confined(folders.as_ref().clone()),
            CommandReach::Denied => SavedReach::Denied,
        };
        Some(Self {
            denied_tools,
            reach,
            allowlist: call::current_tool_allowlist(),
        })
    }

    /// The policy a task's spec keeps, if it keeps one.
    pub fn of(task: &BackgroundTask) -> Option<Self> {
        task.spec
            .get(TURN_POLICY_KEY)
            .and_then(|v| serde_json::from_value(v.clone()).ok())
    }

    pub fn command_reach(&self) -> haruspex_core::agent::CommandReach {
        use haruspex_core::agent::CommandReach;
        match &self.reach {
            SavedReach::Own => CommandReach::Own,
            SavedReach::Confined(folders) => CommandReach::Confined(Arc::new(folders.clone())),
            SavedReach::Denied => CommandReach::Denied,
        }
    }
}

/// The error `update` gives for a task that no longer exists (its owner was
/// deleted). A frontend follower treats it as a cancel.
pub const TASK_GONE: &str = "TaskGone";

/// Where changes go, with whose task it is: `task://changed` in the app,
/// anything in tests.
pub type Emit = Arc<dyn Fn(Option<&str>, &BackgroundTask) + Send + Sync>;
/// How a frontend task is asked to stop: `task://cancel` in the app.
pub type EmitCancel = Arc<dyn Fn(&str) + Send + Sync>;

struct Entry {
    task: BackgroundTask,
    /// The server user it is, or none for the instance's own user.
    user: Option<Arc<str>>,
    /// A Rust task's stop, while it runs; taking it cancels.
    cancel: Option<tokio::sync::oneshot::Sender<()>>,
    last_progress: Option<Instant>,
}

/// The registry, as one user sees it: what it creates is theirs, and it
/// reaches only their tasks. Clones share the registry.
#[derive(Clone)]
pub struct BackgroundTasks {
    inner: Arc<Inner>,
    user: Option<Arc<str>>,
}

struct Inner {
    tasks: Mutex<HashMap<String, Entry>>,
    /// Where each user's tasks are saved.
    scopes: Option<UserScopes>,
    emit: Emit,
    emit_cancel: EmitCancel,
}

impl BackgroundTasks {
    /// Load the saved tasks, ending the Rust ones that died with the last run
    /// and pruning ended ones past `KEEP_ENDED`.
    /// The instance's own user's handle.
    pub fn new(scopes: Option<UserScopes>, emit: Emit, emit_cancel: EmitCancel) -> Self {
        let now = crate::time_util::now_ms_u64();
        let keep_after = now.saturating_sub(KEEP_ENDED.as_millis() as u64);
        let mut map = HashMap::new();
        for scope in scopes.iter().flat_map(UserScopes::all) {
            let user: Option<Arc<str>> = scope.user_id().map(Arc::from);
            let saved = scope.db.load_tasks().unwrap_or_else(|e| {
                log::warn!("background tasks: {e}");
                Vec::new()
            });
            for mut task in saved {
                if task.state.ended() && task.ended_ms.unwrap_or(task.started_ms) < keep_after {
                    if let Err(e) = scope.db.delete_task(&task.id) {
                        log::warn!("background task {}: failed to prune: {e}", task.id);
                    }
                    continue;
                }
                if task.follower == TaskFollower::Rust && !task.state.ended() {
                    task.state = TaskState::Failed;
                    task.error = Some(ENDED_WITH_APP.into());
                    task.ended_ms = Some(now);
                    task.notice_delivered = false;
                    if let Err(e) = scope.db.save_task(&task) {
                        log::warn!("background task {}: {e}", task.id);
                    }
                }
                map.insert(
                    task.id.clone(),
                    Entry {
                        task,
                        user: user.clone(),
                        cancel: None,
                        last_progress: None,
                    },
                );
            }
        }
        BackgroundTasks {
            inner: Arc::new(Inner {
                tasks: Mutex::new(map),
                scopes,
                emit,
                emit_cancel,
            }),
            user: None,
        }
    }

    /// The registry as `user` sees it (none: the instance's own user).
    pub fn for_user(&self, user: Option<&str>) -> Self {
        BackgroundTasks {
            inner: self.inner.clone(),
            user: user.map(Arc::from),
        }
    }

    /// The user this handle is for.
    pub fn user(&self) -> Option<&str> {
        self.user.as_deref()
    }

    fn mine(&self, e: &Entry) -> bool {
        e.user.as_deref() == self.user.as_deref()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        self.inner.tasks.lock_or_recover()
    }

    /// Save `t` in `user`'s tables, and say it changed.
    fn save(&self, user: Option<&str>, t: &BackgroundTask) {
        let Some(scopes) = &self.inner.scopes else {
            return;
        };
        if let Err(e) = scopes.get(user).and_then(|s| s.db.save_task(t)) {
            log::warn!("background task {}: {e}", t.id);
        }
    }

    fn emit(&self, user: Option<&str>, t: &BackgroundTask) {
        (self.inner.emit)(user, t)
    }

    /// Record a new task and announce it.
    pub fn create(
        &self,
        kind: TaskKind,
        owner: &str,
        label: &str,
        follower: TaskFollower,
        mut spec: serde_json::Value,
    ) -> BackgroundTask {
        // Started by a model's tool call: its notice turn gets that turn's reach.
        if let (Some(policy), Some(map)) = (TurnPolicy::current(), spec.as_object_mut()) {
            if let Ok(value) = serde_json::to_value(policy) {
                map.insert(TURN_POLICY_KEY.into(), value);
            }
        }
        let prefix = match kind {
            TaskKind::VideoRender => "render",
            TaskKind::Image => "image",
            TaskKind::Music => "music",
            TaskKind::Video => "video",
            TaskKind::Sound => "sound",
            TaskKind::Model3d => "model3d",
        };
        let task = BackgroundTask {
            id: format!("{prefix}-{}", uuid::Uuid::new_v4().simple()),
            kind,
            owner: owner.into(),
            label: label.into(),
            // A Rust task is started by whoever creates it; a frontend one
            // waits for the runner.
            state: match follower {
                TaskFollower::Rust => TaskState::Running,
                TaskFollower::Frontend => TaskState::Pending,
            },
            follower,
            percent: None,
            eta_secs: None,
            phase: None,
            queue_position: None,
            spec,
            handle: None,
            result: None,
            error: None,
            log_tail: None,
            started_ms: crate::time_util::now_ms_u64(),
            ended_ms: None,
            notice_delivered: false,
        };
        self.save(self.user(), &task);
        self.lock().insert(
            task.id.clone(),
            Entry {
                task: task.clone(),
                user: self.user.clone(),
                cancel: None,
                last_progress: None,
            },
        );
        self.emit(self.user(), &task);
        task
    }

    /// Give a running Rust task its stop.
    pub fn attach_cancel(&self, id: &str, cancel: tokio::sync::oneshot::Sender<()>) {
        if let Some(e) = self.lock().get_mut(id).filter(|e| self.mine(e)) {
            e.cancel = Some(cancel);
        }
    }

    /// Change a task. Progress alone is not saved, and goes out at most every
    /// half second; anything else is saved and goes out at once.
    pub fn update(&self, id: &str, patch: TaskPatch) -> Result<BackgroundTask, String> {
        let progress_only = patch.progress_only();
        let now = Instant::now();
        let (task, send) = {
            let mut map = self.lock();
            let e = map.get_mut(id).filter(|e| self.mine(e)).ok_or(TASK_GONE)?;
            if e.task.state.ended() && !progress_only {
                // An ended task stays as it ended; a late follower's write is dropped.
                return Ok(e.task.clone());
            }
            patch.apply(&mut e.task, crate::time_util::now_ms_u64());
            if e.task.state.ended() {
                e.cancel = None;
            }
            let send = !progress_only
                || e.last_progress
                    .is_none_or(|t| now.duration_since(t) >= PROGRESS_EVERY);
            if send {
                e.last_progress = Some(now);
            }
            (e.task.clone(), send)
        };
        if !progress_only {
            self.save(self.user(), &task);
        }
        if send {
            self.emit(self.user(), &task);
        }
        Ok(task)
    }

    pub fn get(&self, id: &str) -> Option<BackgroundTask> {
        self.lock()
            .get(id)
            .filter(|e| self.mine(e))
            .map(|e| e.task.clone())
    }

    /// Every task, or one owner's, oldest first.
    pub fn list(&self, owner: Option<&str>) -> Vec<BackgroundTask> {
        let mut all: Vec<BackgroundTask> = self
            .lock()
            .values()
            .filter(|e| self.mine(e) && owner.is_none_or(|o| e.task.owner == o))
            .map(|e| e.task.clone())
            .collect();
        all.sort_by_key(|t| t.started_ms);
        all
    }

    /// A task of this kind that hasn't ended, if any, whoever's it is: one
    /// render at a time on the machine.
    pub fn running(&self, kind: TaskKind) -> Option<String> {
        self.lock()
            .values()
            .find(|e| e.task.kind == kind && !e.task.state.ended())
            .map(|e| e.task.id.clone())
    }

    /// Ask a task to stop. A Rust task is stopped here; a frontend one is
    /// asked through `task://cancel`, and its follower ends it. False when it
    /// isn't running.
    pub fn cancel(&self, id: &str) -> bool {
        let (follower, sender) = {
            let mut map = self.lock();
            let Some(e) = map.get_mut(id).filter(|e| self.mine(e)) else {
                return false;
            };
            if e.task.state.ended() {
                return false;
            }
            (e.task.follower, e.cancel.take())
        };
        match follower {
            TaskFollower::Rust => sender.is_some_and(|s| s.send(()).is_ok()),
            TaskFollower::Frontend => {
                (self.inner.emit_cancel)(id);
                true
            }
        }
    }

    /// Stop every Rust task still running (app exit).
    pub fn cancel_all(&self) {
        let senders: Vec<_> = self
            .lock()
            .values_mut()
            .filter_map(|e| e.cancel.take())
            .collect();
        for s in senders {
            let _ = s.send(());
        }
    }

    /// The owner's ended tasks it hasn't heard about, marked heard: what the
    /// desktop's window and a job take. With no window, chats' and Code
    /// sessions' notices are given by `host_tools::task_notices` instead.
    /// Marked on the take, so a notice is never delivered twice; a crash before its
    /// turn runs loses it, and the task's card still shows the result.
    pub fn take_notices(&self, owner: &str) -> Vec<BackgroundTask> {
        let taken: Vec<BackgroundTask> = {
            let mut map = self.lock();
            let mut taken: Vec<BackgroundTask> = map
                .values_mut()
                .filter(|e| {
                    self.mine(e)
                        && e.task.owner == owner
                        && e.task.state.ended()
                        && !e.task.notice_delivered
                })
                .map(|e| {
                    e.task.notice_delivered = true;
                    e.task.clone()
                })
                .collect();
            taken.sort_by_key(|t| t.ended_ms.unwrap_or(t.started_ms));
            taken
        };
        for t in &taken {
            self.save(self.user(), t);
            // Every window's mirror learns the notice has gone.
            self.emit(self.user(), t);
        }
        taken
    }

    /// Every user's ended tasks whose owner hasn't heard of them, for an
    /// owner whose name starts with one of `prefixes`: by user and owner,
    /// each owner's oldest first. Whoever handles them marks them heard
    /// ([`Self::mark_heard`]) once the owner has been told.
    pub fn unheard(&self, prefixes: &[&str]) -> Vec<(Option<String>, String, Vec<BackgroundTask>)> {
        let mut by_owner: HashMap<(Option<String>, String), Vec<BackgroundTask>> = HashMap::new();
        for e in self.lock().values() {
            let t = &e.task;
            if t.state.ended()
                && !t.notice_delivered
                && prefixes.iter().any(|p| t.owner.starts_with(p))
            {
                by_owner
                    .entry((e.user.as_deref().map(str::to_string), t.owner.clone()))
                    .or_default()
                    .push(t.clone());
            }
        }
        let mut out: Vec<_> = by_owner
            .into_iter()
            .map(|((user, owner), mut tasks)| {
                tasks.sort_by_key(|t| t.ended_ms.unwrap_or(t.started_ms));
                (user, owner, tasks)
            })
            .collect();
        out.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
        out
    }

    /// Mark these tasks of this handle's user heard, and say so to every
    /// page's mirror. Ones that are gone or already heard are left alone.
    pub fn mark_heard(&self, ids: &[String]) {
        let marked: Vec<BackgroundTask> = {
            let mut map = self.lock();
            ids.iter()
                .filter_map(|id| {
                    let e = map
                        .get_mut(id)
                        .filter(|e| self.mine(e) && !e.task.notice_delivered)?;
                    e.task.notice_delivered = true;
                    Some(e.task.clone())
                })
                .collect()
        };
        for t in &marked {
            self.save(self.user(), t);
            self.emit(self.user(), t);
        }
    }

    /// Every owner starting `prefix` is gone (`chat:`: every conversation cleared).
    pub fn remove_owners_with_prefix(&self, prefix: &str) {
        let mut owners: Vec<String> = self
            .lock()
            .values()
            .filter(|e| self.mine(e) && e.task.owner.starts_with(prefix))
            .map(|e| e.task.owner.clone())
            .collect();
        owners.sort();
        owners.dedup();
        for owner in owners {
            self.remove_owner(&owner);
        }
    }

    /// The owner is gone: stop its tasks and forget them.
    pub fn remove_owner(&self, owner: &str) {
        let ids: Vec<String> = self
            .lock()
            .values()
            .filter(|e| self.mine(e) && e.task.owner == owner)
            .map(|e| e.task.id.clone())
            .collect();
        for id in &ids {
            self.cancel(id);
        }
        self.lock()
            .retain(|_, e| !(self.mine(e) && e.task.owner == owner));
        let Some(scopes) = &self.inner.scopes else {
            return;
        };
        if let Err(e) = scopes
            .get(self.user())
            .and_then(|s| s.db.delete_tasks_for_owner(owner))
        {
            log::warn!("background tasks for {owner}: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use haruspex_core::db::{InstanceDb, UserDb};
    use haruspex_core::events::EventBus;

    type Seen = Arc<Mutex<Vec<BackgroundTask>>>;
    /// The user a change was emitted for, and the task's id.
    type WhoseTask = (Option<String>, String);

    /// Every user's tables, over one in-memory file.
    fn scopes() -> UserScopes {
        UserScopes::new(
            Arc::new(InstanceDb::open_in_memory()),
            EventBus::default(),
            std::env::temp_dir(),
        )
    }

    /// The instance's own user's tables in `scopes`.
    fn local(scopes: &UserScopes) -> UserDb {
        scopes.local().db
    }

    fn registry(scopes: Option<UserScopes>) -> (BackgroundTasks, Seen, Arc<Mutex<Vec<String>>>) {
        let seen: Seen = Arc::default();
        let cancels: Arc<Mutex<Vec<String>>> = Arc::default();
        let (s, c) = (seen.clone(), cancels.clone());
        let tasks = BackgroundTasks::new(
            scopes,
            Arc::new(move |_, t| s.lock().unwrap().push(t.clone())),
            Arc::new(move |id| c.lock().unwrap().push(id.into())),
        );
        (tasks, seen, cancels)
    }

    fn done() -> TaskPatch {
        TaskPatch {
            state: Some(TaskState::Done),
            result: Some(serde_json::json!({ "path": "out.mp4" })),
            ..Default::default()
        }
    }

    #[test]
    fn a_task_ends_and_its_owner_takes_the_notice_once() {
        let (tasks, seen, _) = registry(None);
        let t = tasks.create(
            TaskKind::VideoRender,
            "chat:a",
            "Rendering ep1",
            TaskFollower::Rust,
            serde_json::json!({}),
        );
        assert_eq!(t.state, TaskState::Running);
        tasks
            .update(
                &t.id,
                TaskPatch {
                    percent: Some(40.0),
                    ..Default::default()
                },
            )
            .unwrap();
        let ended = tasks.update(&t.id, done()).unwrap();
        assert_eq!(ended.state, TaskState::Done);
        assert_eq!(ended.percent, Some(100.0));
        assert!(ended.ended_ms.is_some());

        assert!(tasks.take_notices("chat:b").is_empty());
        let notices = tasks.take_notices("chat:a");
        assert_eq!(notices.len(), 1);
        assert!(notices[0].notice_delivered);
        assert!(tasks.take_notices("chat:a").is_empty());
        // Created, progress, done, and the notice taken.
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 4);
        assert!(seen[3].notice_delivered);
    }

    #[test]
    fn progress_is_throttled_and_changes_are_not() {
        let (tasks, seen, _) = registry(None);
        let t = tasks.create(
            TaskKind::Image,
            "code:s",
            "Drawing",
            TaskFollower::Frontend,
            serde_json::json!({}),
        );
        for p in 1..10 {
            tasks
                .update(
                    &t.id,
                    TaskPatch {
                        percent: Some(p as f64),
                        ..Default::default()
                    },
                )
                .unwrap();
        }
        // Created, and the first progress; the rest come within half a second.
        assert_eq!(seen.lock().unwrap().len(), 2);
        assert_eq!(tasks.get(&t.id).unwrap().percent, Some(9.0));
        tasks
            .update(
                &t.id,
                TaskPatch {
                    state: Some(TaskState::Running),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(seen.lock().unwrap().len(), 3);
    }

    #[test]
    fn an_ended_task_keeps_how_it_ended() {
        let (tasks, _, _) = registry(None);
        let t = tasks.create(
            TaskKind::Image,
            "chat:a",
            "Drawing",
            TaskFollower::Frontend,
            serde_json::json!({}),
        );
        tasks
            .update(
                &t.id,
                TaskPatch {
                    state: Some(TaskState::Cancelled),
                    ..Default::default()
                },
            )
            .unwrap();
        let late = tasks.update(&t.id, done()).unwrap();
        assert_eq!(late.state, TaskState::Cancelled);
    }

    #[test]
    fn cancel_stops_a_rust_task_and_asks_a_frontend_one() {
        let (tasks, _, cancels) = registry(None);
        let r = tasks.create(
            TaskKind::VideoRender,
            "chat:a",
            "R",
            TaskFollower::Rust,
            serde_json::json!({}),
        );
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        tasks.attach_cancel(&r.id, tx);
        assert!(tasks.cancel(&r.id));
        assert!(rx.try_recv().is_ok());

        let f = tasks.create(
            TaskKind::Image,
            "chat:a",
            "F",
            TaskFollower::Frontend,
            serde_json::json!({}),
        );
        assert!(tasks.cancel(&f.id));
        assert_eq!(*cancels.lock().unwrap(), vec![f.id.clone()]);

        tasks
            .update(
                &f.id,
                TaskPatch {
                    state: Some(TaskState::Cancelled),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(!tasks.cancel(&f.id));
        assert!(!tasks.cancel("nope"));
    }

    #[test]
    fn launch_fails_rust_tasks_that_died_with_the_app_and_keeps_frontend_ones() {
        let db = scopes();
        let (tasks, _, _) = registry(Some(db.clone()));
        let r = tasks.create(
            TaskKind::VideoRender,
            "chat:a",
            "R",
            TaskFollower::Rust,
            serde_json::json!({}),
        );
        let f = tasks.create(
            TaskKind::Image,
            "chat:a",
            "F",
            TaskFollower::Frontend,
            serde_json::json!({}),
        );
        tasks
            .update(
                &f.id,
                TaskPatch {
                    state: Some(TaskState::Running),
                    handle: Some(serde_json::json!({ "jobId": "j1" })),
                    ..Default::default()
                },
            )
            .unwrap();

        let (again, _, _) = registry(Some(db));
        let r = again.get(&r.id).unwrap();
        assert_eq!(r.state, TaskState::Failed);
        assert_eq!(r.error.as_deref(), Some(ENDED_WITH_APP));
        assert!(!r.notice_delivered);
        let f = again.get(&f.id).unwrap();
        assert_eq!(f.state, TaskState::Running);
        assert_eq!(f.handle, Some(serde_json::json!({ "jobId": "j1" })));
        assert_eq!(again.take_notices("chat:a").len(), 1);
    }

    #[test]
    fn launch_prunes_tasks_that_ended_long_ago() {
        let db = scopes();
        let (tasks, _, _) = registry(Some(db.clone()));
        let old = tasks.create(
            TaskKind::Image,
            "chat:a",
            "Old",
            TaskFollower::Frontend,
            serde_json::json!({}),
        );
        let mut t = tasks.update(&old.id, done()).unwrap();
        t.ended_ms = Some(1);
        local(&db).save_task(&t).unwrap();
        let recent = tasks.create(
            TaskKind::Image,
            "chat:a",
            "New",
            TaskFollower::Frontend,
            serde_json::json!({}),
        );
        tasks.update(&recent.id, done()).unwrap();

        let (again, _, _) = registry(Some(db.clone()));
        assert!(again.get(&old.id).is_none());
        assert!(again.get(&recent.id).is_some());
        assert_eq!(local(&db).load_tasks().unwrap().len(), 1);
    }

    #[test]
    fn removing_an_owner_stops_and_forgets_its_tasks() {
        let db = scopes();
        let (tasks, _, cancels) = registry(Some(db.clone()));
        let a = tasks.create(
            TaskKind::Image,
            "chat:a",
            "A",
            TaskFollower::Frontend,
            serde_json::json!({}),
        );
        let b = tasks.create(
            TaskKind::Image,
            "chat:b",
            "B",
            TaskFollower::Frontend,
            serde_json::json!({}),
        );
        tasks.remove_owner("chat:a");
        assert_eq!(*cancels.lock().unwrap(), vec![a.id.clone()]);
        assert!(tasks.get(&a.id).is_none());
        assert_eq!(tasks.update(&a.id, done()).unwrap_err(), TASK_GONE);
        assert_eq!(
            tasks.list(None).iter().map(|t| &t.id).collect::<Vec<_>>(),
            vec![&b.id]
        );
        assert_eq!(local(&db).load_tasks().unwrap().len(), 1);
    }

    #[test]
    fn a_users_handle_reaches_only_their_tasks() {
        let seen: Arc<Mutex<Vec<WhoseTask>>> = Arc::default();
        let s = seen.clone();
        let tasks = BackgroundTasks::new(
            Some(scopes()),
            Arc::new(move |user, t| {
                s.lock()
                    .unwrap()
                    .push((user.map(str::to_string), t.id.clone()))
            }),
            Arc::new(|_| {}),
        );
        let (ann, bob) = (tasks.for_user(Some("ann")), tasks.for_user(Some("bob")));
        let a = ann.create(
            TaskKind::Image,
            "chat:a",
            "A",
            TaskFollower::Frontend,
            serde_json::json!({}),
        );
        ann.update(&a.id, done()).unwrap();
        assert_eq!(
            seen.lock().unwrap()[0],
            (Some("ann".to_string()), a.id.clone())
        );

        assert!(bob.list(None).is_empty());
        assert!(tasks.list(None).is_empty());
        assert!(bob.get(&a.id).is_none());
        assert!(!bob.cancel(&a.id));
        assert_eq!(bob.update(&a.id, done()).unwrap_err(), TASK_GONE);
        assert!(bob.take_notices("chat:a").is_empty());
        bob.remove_owner("chat:a");

        assert_eq!(ann.list(None).len(), 1);
        assert_eq!(ann.take_notices("chat:a").len(), 1);
    }

    #[test]
    fn enums_serialise_snake_case() {
        let v = serde_json::to_value(TaskKind::VideoRender).unwrap();
        assert_eq!(v, "video_render");
        assert_eq!(
            serde_json::to_value(TaskFollower::Frontend).unwrap(),
            "frontend"
        );
    }
}
