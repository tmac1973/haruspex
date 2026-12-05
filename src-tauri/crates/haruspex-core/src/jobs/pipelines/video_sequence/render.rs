//! The Render stage's waiting. A render is a background task like the
//! `video_render` tool's, owned by the run (`job:<run id>`) so its notice
//! never reaches a chat. The stage waits for it, cancels it when the run is
//! stopped, and takes its notice when it ends.
//!
//! Ports `src/lib/agent/jobs/types/video-sequence/render.ts`. What the
//! waiting reaches outside itself for is [`RenderDeps`]; [`IoRender`] is it
//! over the app's commands.

use std::time::Duration;

use async_trait::async_trait;

use super::io::RunIo;
use super::report::RenderResult;
use super::stage_error::StageError;
use super::stages::RENDER;
use super::step_marks::StepMarks;
use crate::db::types::{BackgroundTask, TaskState};

/// How often the stage looks at its render, in milliseconds (`POLL_MS`).
pub const POLL_MS: u64 = 3000;

/// What the waiting reaches outside itself for (`RenderDeps`).
#[async_trait]
pub trait RenderDeps: Send + Sync {
    /// Start the render for `owner`.
    async fn start(&self, owner: &str) -> Result<BackgroundTask, StageError>;
    /// `owner`'s tasks as they are now.
    async fn list(&self, owner: &str) -> Result<Vec<BackgroundTask>, StageError>;
    async fn cancel(&self, id: &str) -> Result<(), String>;
    async fn take_notices(&self, owner: &str) -> Result<(), String>;
    /// Wait `ms`; `Err(Cancelled)` when the run is stopped first
    /// (`sleepOrAbort`).
    async fn wait(&self, ms: u64) -> Result<(), StageError>;
    fn status(&self, text: &str);
}

/// JavaScript's `Math.round`: halves go up.
fn js_round(n: f64) -> f64 {
    (n + 0.5).floor()
}

/// A task's state as the TS writes it.
fn state_word(state: TaskState) -> &'static str {
    match state {
        TaskState::Pending => "pending",
        TaskState::Running => "running",
        TaskState::Done => "done",
        TaskState::Failed => "failed",
        TaskState::Cancelled => "cancelled",
    }
}

/// Poll until `task` ends, keeping it up to date.
async fn poll(
    owner: &str,
    deps: &dyn RenderDeps,
    task: &mut BackgroundTask,
) -> Result<(), StageError> {
    while !task.state.ended() {
        deps.wait(POLL_MS).await?;
        let now = deps
            .list(owner)
            .await?
            .into_iter()
            .find(|t| t.id == task.id);
        if let Some(now) = now {
            *task = now;
        }
        if let Some(percent) = task.percent {
            deps.status(&format!("Rendering: {}%", js_round(percent)));
        }
    }
    Ok(())
}

/// Render and wait (`renderAndWait`); the render's result, or why it
/// failed.
pub async fn render_and_wait(
    owner: &str,
    deps: &dyn RenderDeps,
) -> Result<RenderResult, StageError> {
    let mut task = deps.start(owner).await?;
    let waited = poll(owner, deps, &mut task).await;
    if waited.is_err() && !task.state.ended() {
        let _ = deps.cancel(&task.id).await;
    }
    let _ = deps.take_notices(owner).await;
    waited?;
    if task.state != TaskState::Done {
        return Err(StageError::Failed(format!(
            "The render {}: {}.",
            state_word(task.state),
            task.error.as_deref().unwrap_or("no reason given")
        )));
    }
    serde_json::from_value(task.result.unwrap_or_default())
        .map_err(|e| StageError::Failed(format!("The render gave no result it could read: {e}.")))
}

/// The deps over the app's commands (`tauriRenderDeps`): `project` with
/// `encoder`, its progress on the Render step.
pub struct IoRender<'a> {
    pub io: &'a RunIo,
    pub marks: &'a dyn StepMarks,
    pub project: &'a str,
    pub encoder: &'a str,
}

#[async_trait]
impl RenderDeps for IoRender<'_> {
    async fn start(&self, owner: &str) -> Result<BackgroundTask, StageError> {
        let io = self.io;
        io.render_start(Some(self.project), owner, self.encoder)
            .await
            .map_err(|e| io.failed(e))
    }

    async fn list(&self, owner: &str) -> Result<Vec<BackgroundTask>, StageError> {
        let io = self.io;
        io.tasks(owner).await.map_err(|e| io.failed(e))
    }

    async fn cancel(&self, id: &str) -> Result<(), String> {
        self.io.cancel_task(id).await
    }

    async fn take_notices(&self, owner: &str) -> Result<(), String> {
        self.io.take_notices(owner).await
    }

    async fn wait(&self, ms: u64) -> Result<(), StageError> {
        tokio::select! {
            _ = self.io.cancel.cancelled() => Err(StageError::Cancelled),
            _ = tokio::time::sleep(Duration::from_millis(ms)) => Ok(()),
        }
    }

    fn status(&self, text: &str) {
        self.marks.status(RENDER, text);
    }
}

#[cfg(test)]
pub(crate) mod fake {
    //! Background tasks as a test writes them.

    use serde_json::Value;

    use super::*;
    use crate::db::types::{TaskFollower, TaskKind};

    /// Render task `r1` in `state`.
    pub fn task(
        state: TaskState,
        percent: Option<f64>,
        result: Option<Value>,
        error: Option<&str>,
    ) -> BackgroundTask {
        BackgroundTask {
            id: "r1".into(),
            kind: TaskKind::VideoRender,
            owner: "job:9".into(),
            label: "Rendering ep1".into(),
            state,
            follower: TaskFollower::Rust,
            percent,
            eta_secs: None,
            phase: None,
            queue_position: None,
            spec: Value::Null,
            handle: None,
            result,
            error: error.map(str::to_string),
            log_tail: None,
            started_ms: 0,
            ended_ms: None,
            notice_delivered: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use serde_json::json;

    use super::fake::task;
    use super::*;
    use crate::sync_util::LockExt;

    /// Answers `list` from `states` in turn and records the rest.
    struct Fake {
        states: Mutex<VecDeque<BackgroundTask>>,
        log: Mutex<Vec<String>>,
        status: Mutex<Vec<String>>,
        /// `wait` fails as a stopped run's does.
        stopped: bool,
    }

    fn fake(states: Vec<BackgroundTask>) -> Fake {
        Fake {
            states: Mutex::new(states.into()),
            log: Mutex::default(),
            status: Mutex::default(),
            stopped: false,
        }
    }

    #[async_trait]
    impl RenderDeps for Fake {
        async fn start(&self, owner: &str) -> Result<BackgroundTask, StageError> {
            self.log.lock_or_recover().push(format!("start {owner}"));
            Ok(task(TaskState::Running, None, None, None))
        }
        async fn list(&self, _owner: &str) -> Result<Vec<BackgroundTask>, StageError> {
            Ok(self
                .states
                .lock_or_recover()
                .pop_front()
                .into_iter()
                .collect())
        }
        async fn cancel(&self, id: &str) -> Result<(), String> {
            self.log.lock_or_recover().push(format!("cancel {id}"));
            Ok(())
        }
        async fn take_notices(&self, owner: &str) -> Result<(), String> {
            self.log.lock_or_recover().push(format!("notices {owner}"));
            Ok(())
        }
        async fn wait(&self, _ms: u64) -> Result<(), StageError> {
            if self.stopped {
                Err(StageError::Cancelled)
            } else {
                Ok(())
            }
        }
        fn status(&self, text: &str) {
            self.status.lock_or_recover().push(text.into());
        }
    }

    fn rendered() -> RenderResult {
        RenderResult {
            path: "ep1/renders/ep1.mp4".into(),
            abs_path: "/v/ep1/renders/ep1.mp4".into(),
            check: None,
        }
    }

    #[tokio::test]
    async fn waits_for_the_render_and_takes_its_notice() {
        let result = json!({ "path": "ep1/renders/ep1.mp4", "absPath": "/v/ep1/renders/ep1.mp4", "check": null });
        let deps = fake(vec![
            task(TaskState::Running, Some(40.0), None, None),
            task(TaskState::Done, None, Some(result), None),
        ]);
        let got = render_and_wait("job:9", &deps).await.unwrap();
        assert_eq!(got, rendered());
        assert_eq!(
            *deps.log.lock_or_recover(),
            ["start job:9", "notices job:9"]
        );
        assert_eq!(*deps.status.lock_or_recover(), ["Rendering: 40%"]);
    }

    #[tokio::test]
    async fn fails_with_the_render_s_reason_and_cancels_it_when_the_run_is_stopped() {
        let deps = fake(vec![task(
            TaskState::Failed,
            None,
            None,
            Some("melt crashed"),
        )]);
        assert_eq!(
            render_and_wait("job:9", &deps).await,
            Err(StageError::Failed(
                "The render failed: melt crashed.".into()
            ))
        );

        let mut stopped = fake(vec![task(TaskState::Running, None, None, None)]);
        stopped.stopped = true;
        assert_eq!(
            render_and_wait("job:9", &stopped).await,
            Err(StageError::Cancelled)
        );
        assert_eq!(
            *stopped.log.lock_or_recover(),
            ["start job:9", "cancel r1", "notices job:9"]
        );
    }
}
