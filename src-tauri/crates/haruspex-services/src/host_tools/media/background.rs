//! Generation tools that run in the background with no window.
//!
//! With a window open, a tool that hands its work to the background records
//! a task and answers at once, and the main window's task runner does the
//! work after the turn has ended (`src/lib/tasks/runner.svelte.ts`). With no
//! window there is no runner, so the work is followed here instead: the task
//! is the registry's (`crate::tasks`) like any other, with `TaskFollower::Rust`
//! so the window's runner leaves it alone, the window's card on the step,
//! and a result in the shape the window's notice text and card read. When it
//! ends, its owner hears of it the way it hears of the window's tasks: the
//! notice waits in the registry until it is given (by the window, or with
//! no window by `host_tools::task_notices`).
//!
//! Only a turn with a chat or Code session to tell hands work to the
//! background (`taskOwner`, `canRunInBackground`); any other waits for it.

use std::future::Future;

use haruspex_core::inference::CancellationToken;
use haruspex_core::tools::{StepTask, ToolOutput};
use serde_json::Value;

use super::MediaHost;
use crate::tasks::{BackgroundTask, BackgroundTasks, TaskFollower, TaskKind, TaskPatch, TaskState};

/// The registry's owner for a turn's chat or Code session (`taskOwner`);
/// `None` when there is neither.
pub fn owner_key(conversation_id: Option<&str>, code_session_id: Option<&str>) -> Option<String> {
    if let Some(session) = code_session_id.filter(|s| !s.is_empty()) {
        return Some(format!("code:{session}"));
    }
    conversation_id
        .filter(|c| !c.is_empty())
        .map(|c| format!("chat:{c}"))
}

/// The host's task registry, when it has one.
pub fn registry(host: &MediaHost) -> Option<BackgroundTasks> {
    host.tasks.clone()
}

/// Where a turn's background work goes: its owner and the registry, when it
/// has both.
pub fn place(
    host: &MediaHost,
    (conversation_id, code_session_id): (Option<&str>, Option<&str>),
) -> Option<(String, BackgroundTasks)> {
    owner_key(conversation_id, code_session_id).zip(registry(host))
}

/// How a task's work failed: why, and whether it was stopped.
pub trait Ended {
    fn into_end(self) -> (String, bool);
}

impl Ended for String {
    fn into_end(self) -> (String, bool) {
        (self, false)
    }
}

/// What the work of a task is handed: its stop, and where it says how it is
/// doing.
pub struct TaskRun {
    pub cancel: CancellationToken,
    tasks: BackgroundTasks,
    id: String,
}

impl TaskRun {
    /// Change the task: progress (the registry sends it at most every half
    /// second) or its handle. A task that is gone (its owner was deleted)
    /// stops its work.
    pub fn patch(&self, patch: TaskPatch) {
        if self.tasks.update(&self.id, patch).is_err() {
            self.cancel.cancel();
        }
    }
}

/// Record a Rust-followed task of `kind` for `owner`, run `work` for it in
/// the background, and record how it ended: its result, `cancelled` when it
/// was stopped, else `failed` with why (`dispatch` in `runner.svelte.ts`).
pub fn start<W, F, E>(
    tasks: &BackgroundTasks,
    kind: TaskKind,
    owner: &str,
    label: &str,
    spec: Value,
    work: W,
) -> BackgroundTask
where
    W: FnOnce(TaskRun) -> F + Send + 'static,
    F: Future<Output = Result<Value, E>> + Send + 'static,
    E: Ended + Send + 'static,
{
    let task = tasks.create(kind, owner, label, TaskFollower::Rust, spec);
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    tasks.attach_cancel(&task.id, stop_tx);
    let cancel = CancellationToken::new();
    let run = TaskRun {
        cancel: cancel.clone(),
        tasks: tasks.clone(),
        id: task.id.clone(),
    };
    let (tasks, id) = (tasks.clone(), task.id.clone());
    tokio::spawn(async move {
        let stopper = cancel.clone();
        let stop = tokio::spawn(async move {
            if stop_rx.await.is_ok() {
                stopper.cancel();
            }
        });
        let ended = work(run).await;
        stop.abort();
        let patch = match ended {
            Ok(result) => TaskPatch {
                state: Some(TaskState::Done),
                result: Some(result),
                ..TaskPatch::default()
            },
            Err(e) => {
                let (message, stopped) = e.into_end();
                if stopped || cancel.is_cancelled() {
                    TaskPatch {
                        state: Some(TaskState::Cancelled),
                        ..TaskPatch::default()
                    }
                } else {
                    TaskPatch {
                        state: Some(TaskState::Failed),
                        error: Some(message),
                        ..TaskPatch::default()
                    }
                }
            }
        };
        if let Err(e) = tasks.update(&id, patch) {
            log::warn!("task {id} ended, but could not be recorded: {e}");
        }
    });
    task
}

/// What a start answers (`startImageTask`, `startMusicTask`, …): the task
/// started, `said` straight after its id (from its own punctuation on), how
/// long it `takes` when that is minutes (`"A clip"`), and what the notice
/// brings to `place` (`"the picture"`).
pub fn started_text(task_id: &str, said: &str, takes: Option<&str>, place: &str) -> String {
    let notice = format!(
        "notification turn here when it finishes, with {place} to place — do NOT poll for it; \
         continue with other work or wrap up."
    );
    match takes {
        Some(what) => format!(
            "Started in the background (task {task_id}){said} {what} takes minutes; you'll get a \
             {notice}"
        ),
        None => format!("Started in the background (task {task_id}){said} You'll get a {notice}"),
    }
}

/// The start's answer, with the task's card on the step.
pub fn started_output(task: &BackgroundTask, text: String) -> ToolOutput {
    ToolOutput {
        task: Some(Box::new(StepTask {
            task_id: task.id.clone(),
            label: task.label.clone(),
        })),
        ..ToolOutput::ok(text)
    }
}

/// Whether a call asked to run in the background (`background: true`).
pub fn asked(args: &Value) -> bool {
    args.get("background").and_then(Value::as_bool) == Some(true)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    pub fn registry() -> (BackgroundTasks, Arc<Mutex<Vec<BackgroundTask>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let heard = seen.clone();
        let tasks = BackgroundTasks::new(
            None,
            Arc::new(move |_, t: &BackgroundTask| heard.lock().unwrap().push(t.clone())),
            Arc::new(|_| {}),
        );
        (tasks, seen)
    }

    pub async fn ended(tasks: &BackgroundTasks, id: &str) -> BackgroundTask {
        for _ in 0..400 {
            let task = tasks.get(id).unwrap();
            if task.state.ended() {
                return task;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("task {id} never ended");
    }

    #[test]
    fn the_owner_is_the_code_session_else_the_chat() {
        assert_eq!(
            owner_key(Some("c1"), Some("s1")).as_deref(),
            Some("code:s1")
        );
        assert_eq!(owner_key(Some("c1"), None).as_deref(), Some("chat:c1"));
        assert_eq!(owner_key(Some(""), Some("")), None);
        assert_eq!(owner_key(None, None), None);
    }

    #[test]
    fn only_a_call_that_asks_runs_in_the_background() {
        assert!(asked(&json!({ "background": true })));
        assert!(!asked(&json!({ "background": "yes" })));
        assert!(!asked(&json!({})));
    }

    #[tokio::test]
    async fn a_task_of_any_kind_ends_with_its_result_or_why_not() {
        let (tasks, _) = registry();
        let done = start(
            &tasks,
            TaskKind::Image,
            "chat:c1",
            "Drawing a fox",
            json!({}),
            |_| async { Ok::<_, String>(json!({ "hash": "h" })) },
        );
        assert_eq!(done.kind, TaskKind::Image);
        assert_eq!(done.follower, TaskFollower::Rust);
        let done = ended(&tasks, &done.id).await;
        assert_eq!(done.state, TaskState::Done);
        assert_eq!(tasks.take_notices("chat:c1").len(), 1);

        let failed = start(
            &tasks,
            TaskKind::Music,
            "chat:c1",
            "Making a song",
            json!({}),
            |_| async { Err::<Value, _>("Could not make it: the server is away".to_string()) },
        );
        let failed = ended(&tasks, &failed.id).await;
        assert_eq!(failed.state, TaskState::Failed);
        assert_eq!(
            failed.error.as_deref(),
            Some("Could not make it: the server is away")
        );
    }
}
