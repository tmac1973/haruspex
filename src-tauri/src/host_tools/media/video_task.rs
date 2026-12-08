//! `generate_video` and `upscale_video` in the background with no window.
//!
//! The window never makes a clip inside the turn: the tool records a `video`
//! task and answers at once, and the main window's task runner makes it after
//! the turn has ended (`startVideoTask` and `runVideoJob` in
//! `src/lib/agent/tools/_videoJob.ts`). With no window the tools did the
//! whole clip inside the call, so a turn waited minutes on it and showed
//! nothing while it did.
//!
//! Here a Chat or Code turn gets what the window gives it: a task in the
//! registry (`crate::tasks`), followed in Rust, with the same answer, the
//! same card on the step, progress as the window's follower reports it, and
//! a result in the window's `VideoTaskResult` shape. When the task ends, its
//! owner hears of it the way it hears of the window's: the notice waits in
//! the registry until the chat or session takes it.
//!
//! A turn with no chat or session to tell (a job, Shell) still waits for its
//! clip: nobody would hear how a background one ended.

use std::future::Future;

use haruspex_core::inference::CancellationToken;
use haruspex_core::job_video::{
    VideoError, VideoErrorKind, VideoPhase, VideoProgress, VideoUpdate,
};
use haruspex_core::tools::{StepTask, ToolOutput};
use serde_json::{json, Value};

use super::video::Owner;
use crate::tasks::{BackgroundTask, BackgroundTasks, TaskFollower, TaskKind, TaskPatch, TaskState};

/// The registry's owner for a turn's chat or Code session (`taskOwner`);
/// `None` when there is neither.
pub fn owner_key(owner: &Owner) -> Option<String> {
    if let Some(session) = owner.code_session_id.as_deref().filter(|s| !s.is_empty()) {
        return Some(format!("code:{session}"));
    }
    owner
        .conversation_id
        .as_deref()
        .filter(|c| !c.is_empty())
        .map(|c| format!("chat:{c}"))
}

/// What a clip's start answers (`startVideoTask`).
pub fn started_text(task_id: &str, notes: &[String]) -> String {
    let changed = if notes.is_empty() {
        String::new()
    } else {
        format!(" {}", notes.join(" "))
    };
    format!(
        "Started in the background (task {task_id}).{changed} A clip takes minutes; you'll get a \
         notification turn here when it finishes, with the player line to place — do NOT poll \
         for it; continue with other work or wrap up."
    )
}

/// What an upscale's start answers (`startVideoUpscaleTask`).
pub fn upscale_started_text(
    task_id: &str,
    (width, height): (u32, u32),
    scale: u32,
    upscaler: &str,
) -> String {
    format!(
        "Started in the background (task {task_id}): {width}×{height} to {}×{} with {upscaler}. \
         An upscale takes minutes; you'll get a notification turn here when it finishes, with \
         the player line to place — do NOT poll for it; continue with other work or wrap up.",
        width * scale,
        height * scale
    )
}

/// A clip's progress as the task's (`videoEnv` in `followers.ts`).
pub fn progress_patch(p: &VideoProgress) -> TaskPatch {
    let phase = match p.phase {
        VideoPhase::Queued => "queued",
        VideoPhase::Starting => "loading the model",
        VideoPhase::Generating => "generating",
        VideoPhase::Saving => "saving",
    };
    let percent = match (p.step, p.total_steps) {
        (Some(step), Some(total)) if step > 0 && total > 0 => {
            Some(100.0 * f64::from(step) / f64::from(total))
        }
        _ => None,
    };
    let queue_position = match (p.phase, p.ahead) {
        (VideoPhase::Queued, Some(ahead)) if ahead > 0 => Some(ahead + 1),
        _ => None,
    };
    TaskPatch {
        phase: Some(phase.to_string()),
        percent,
        queue_position,
        ..TaskPatch::default()
    }
}

/// What the work of a task is handed: its stop, and where it says how it is
/// doing and which job the server took.
pub struct TaskRun {
    pub cancel: CancellationToken,
    tasks: BackgroundTasks,
    id: String,
}

impl TaskRun {
    /// Pass a backend's update on to the task: progress (the registry sends
    /// it at most every half second), or the job's handle, kept with it.
    pub fn listen(&self, update: VideoUpdate) {
        let patch = match update {
            VideoUpdate::Progress(p) => progress_patch(&p),
            VideoUpdate::Handed(handle) => TaskPatch {
                handle: serde_json::to_value(handle).ok(),
                ..TaskPatch::default()
            },
        };
        if self.tasks.update(&self.id, patch).is_err() {
            // The task is gone (its owner was deleted): stop its work.
            self.cancel.cancel();
        }
    }
}

/// Record a Rust-followed `video` task for `owner`, run `work` for it in
/// the background, and record how it ended: its result, `cancelled` when it
/// was stopped, else `failed` with why (`dispatch` in `runner.svelte.ts`).
pub fn start<W, F>(
    tasks: &BackgroundTasks,
    owner: &str,
    label: &str,
    spec: Value,
    work: W,
) -> BackgroundTask
where
    W: FnOnce(TaskRun) -> F + Send + 'static,
    F: Future<Output = Result<Value, VideoError>> + Send + 'static,
{
    let task = tasks.create(TaskKind::Video, owner, label, TaskFollower::Rust, spec);
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    tasks.attach_cancel(&task.id, stop_tx);
    let cancel = CancellationToken::new();
    let run = TaskRun {
        cancel: cancel.clone(),
        tasks: tasks.clone(),
        id: task.id.clone(),
    };
    let (tasks, id) = (tasks.clone(), task.id.clone());
    tauri::async_runtime::spawn(async move {
        let stopper = cancel.clone();
        let stop = tauri::async_runtime::spawn(async move {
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
            Err(e) if cancel.is_cancelled() || e.kind == VideoErrorKind::Cancelled => TaskPatch {
                state: Some(TaskState::Cancelled),
                ..TaskPatch::default()
            },
            Err(e) => TaskPatch {
                state: Some(TaskState::Failed),
                error: Some(e.message),
                ..TaskPatch::default()
            },
        };
        if let Err(e) = tasks.update(&id, patch) {
            log::warn!("video task {id} ended, but could not be recorded: {e}");
        }
    });
    task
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

/// A finished clip as the window's `VideoTaskResult`, which its notice and
/// card read.
pub struct ClipResult<'a> {
    pub made: &'a haruspex_core::job_video::VideoResult,
    pub title: &'a str,
    pub served_by: &'a str,
    pub notes: &'a [String],
    pub saved: Option<&'a str>,
    pub upscaled_from: Option<(u32, u32)>,
}

impl ClipResult<'_> {
    pub fn to_json(&self) -> Value {
        let made = self.made;
        let mut out = json!({
            "hash": made.hash,
            "mime": made.mime,
            "title": self.title,
            "width": made.width,
            "height": made.height,
            "frames": made.frames,
            "fps": made.fps,
            "seed": made.seed,
            "model": made.model,
            "servedBy": self.served_by,
            "hasAudio": made.has_audio,
            "notes": self.notes,
            "saved": self.saved,
        });
        if let Some(cost) = made.cost_usd {
            out["costUsd"] = json!(cost);
        }
        if let Some((width, height)) = self.upscaled_from {
            out["upscaledFrom"] = json!({ "width": width, "height": height });
        }
        out
    }
}

/// The app's task registry, when it has one.
pub fn registry(app: &tauri::AppHandle) -> Option<BackgroundTasks> {
    use tauri::Manager;
    app.try_state::<BackgroundTasks>()
        .map(|t| t.inner().clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use haruspex_core::job_video::VideoResult;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    #[test]
    fn the_owner_is_the_code_session_else_the_chat() {
        let both = Owner {
            conversation_id: Some("c1".into()),
            code_session_id: Some("s1".into()),
        };
        assert_eq!(owner_key(&both).as_deref(), Some("code:s1"));
        let chat = Owner {
            conversation_id: Some("c1".into()),
            code_session_id: None,
        };
        assert_eq!(owner_key(&chat).as_deref(), Some("chat:c1"));
        assert_eq!(owner_key(&Owner::default()), None);
    }

    #[test]
    fn the_answers_read_as_the_windows() {
        assert_eq!(
            started_text("video-1", &["Shortened to 33 frames.".into()]),
            "Started in the background (task video-1). Shortened to 33 frames. A clip takes \
             minutes; you'll get a notification turn here when it finishes, with the player line \
             to place — do NOT poll for it; continue with other work or wrap up."
        );
        assert!(started_text("video-1", &[])
            .starts_with("Started in the background (task video-1). A clip"));
        assert_eq!(
            upscale_started_text("video-2", (832, 480), 2, "seedvr"),
            "Started in the background (task video-2): 832×480 to 1664×960 with seedvr. An \
             upscale takes minutes; you'll get a notification turn here when it finishes, with \
             the player line to place — do NOT poll for it; continue with other work or wrap up."
        );
    }

    #[test]
    fn progress_reads_as_the_windows_follower_says_it() {
        let queued = VideoProgress {
            ahead: Some(2),
            ..VideoProgress::phase(VideoPhase::Queued)
        };
        let p = progress_patch(&queued);
        assert_eq!(
            (p.phase.as_deref(), p.queue_position),
            (Some("queued"), Some(3))
        );
        let p = progress_patch(&VideoProgress::phase(VideoPhase::Starting));
        assert_eq!(p.phase.as_deref(), Some("loading the model"));
        let going = VideoProgress {
            step: Some(5),
            total_steps: Some(20),
            ..VideoProgress::phase(VideoPhase::Generating)
        };
        let p = progress_patch(&going);
        assert_eq!(
            (p.phase.as_deref(), p.percent),
            (Some("generating"), Some(25.0))
        );
        assert_eq!(p.queue_position, None);
    }

    #[test]
    fn the_result_has_the_windows_shape() {
        let made = VideoResult {
            hash: "h".into(),
            mime: "video/webm".into(),
            width: 1664,
            height: 960,
            frames: 33,
            fps: 16.0,
            seed: 7,
            model: "seedvr".into(),
            has_audio: false,
            cost_usd: Some(0.5),
            ..VideoResult::default()
        };
        let result = ClipResult {
            made: &made,
            title: "Kite",
            served_by: "llama-toolchest at compute2",
            notes: &["n".into()],
            saved: None,
            upscaled_from: Some((832, 480)),
        };
        assert_eq!(
            result.to_json(),
            json!({
                "hash": "h", "mime": "video/webm", "title": "Kite", "width": 1664, "height": 960,
                "frames": 33, "fps": 16.0, "seed": 7, "model": "seedvr",
                "servedBy": "llama-toolchest at compute2", "hasAudio": false, "notes": ["n"],
                "saved": null, "costUsd": 0.5, "upscaledFrom": { "width": 832, "height": 480 }
            })
        );
    }

    fn registry() -> (BackgroundTasks, Arc<Mutex<Vec<BackgroundTask>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let heard = seen.clone();
        let tasks = BackgroundTasks::new(
            None,
            Arc::new(move |t: &BackgroundTask| heard.lock().unwrap().push(t.clone())),
            Arc::new(|_| {}),
        );
        (tasks, seen)
    }

    async fn ended(tasks: &BackgroundTasks, id: &str) -> BackgroundTask {
        for _ in 0..200 {
            let task = tasks.get(id).unwrap();
            if task.state.ended() {
                return task;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("task {id} never ended");
    }

    #[tokio::test]
    async fn a_task_runs_in_the_background_and_ends_with_its_result() {
        let (tasks, seen) = registry();
        let task = start(
            &tasks,
            "chat:c1",
            "Making Kite",
            json!({}),
            |run| async move {
                run.listen(VideoUpdate::Progress(VideoProgress {
                    step: Some(1),
                    total_steps: Some(4),
                    ..VideoProgress::phase(VideoPhase::Generating)
                }));
                Ok(json!({ "hash": "h" }))
            },
        );
        assert_eq!(task.state, TaskState::Running);
        assert_eq!(task.follower, TaskFollower::Rust);
        assert_eq!(task.kind, TaskKind::Video);
        let done = ended(&tasks, &task.id).await;
        assert_eq!(done.state, TaskState::Done);
        assert_eq!(done.result, Some(json!({ "hash": "h" })));
        // Its owner has a notice waiting.
        assert_eq!(tasks.take_notices("chat:c1").len(), 1);
        assert!(seen.lock().unwrap().iter().any(|t| t.percent == Some(25.0)));
    }

    #[tokio::test]
    async fn a_failure_says_why_and_a_stop_cancels() {
        let (tasks, _) = registry();
        let failed = start(&tasks, "chat:c1", "Making Kite", json!({}), |_| async {
            Err(VideoError::new(
                VideoErrorKind::Rejected,
                "Wan: prompt too long",
            ))
        });
        let failed = ended(&tasks, &failed.id).await;
        assert_eq!(failed.state, TaskState::Failed);
        assert_eq!(failed.error.as_deref(), Some("Wan: prompt too long"));

        let slow = start(
            &tasks,
            "chat:c1",
            "Making Kite",
            json!({}),
            |run| async move {
                run.cancel.cancelled().await;
                Err(VideoError::new(VideoErrorKind::Unreachable, "dropped"))
            },
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(tasks.cancel(&slow.id));
        assert_eq!(ended(&tasks, &slow.id).await.state, TaskState::Cancelled);
    }
}
