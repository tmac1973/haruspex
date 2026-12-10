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

use haruspex_core::job_video::{
    VideoError, VideoErrorKind, VideoPhase, VideoProgress, VideoUpdate,
};
use serde_json::{json, Value};

pub use super::background::started_output;
use super::background::{Ended, TaskRun};
use super::video::Owner;
use super::MediaHost;
use crate::tasks::{BackgroundTask, BackgroundTasks, TaskKind, TaskPatch};

/// Where a turn's clip goes: its owner and the registry, when it has both.
pub fn place(host: &MediaHost, owner: &Owner) -> Option<(String, BackgroundTasks)> {
    super::background::place(
        host,
        (
            owner.conversation_id.as_deref(),
            owner.code_session_id.as_deref(),
        ),
    )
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

/// Pass a backend's update on to the task: progress (the registry sends it
/// at most every half second), or the job's handle, kept with it.
pub fn listen(run: &TaskRun, update: VideoUpdate) {
    run.patch(match update {
        VideoUpdate::Progress(p) => progress_patch(&p),
        VideoUpdate::Handed(handle) => TaskPatch {
            handle: serde_json::to_value(handle).ok(),
            ..TaskPatch::default()
        },
    });
}

/// Record a Rust-followed `video` task for `owner` and run `work` for it in
/// the background ([`super::background::start`]).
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
    super::background::start(tasks, TaskKind::Video, owner, label, spec, work)
}

impl Ended for VideoError {
    fn into_end(self) -> (String, bool) {
        let cancelled = self.kind == VideoErrorKind::Cancelled;
        (self.message, cancelled)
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

#[cfg(test)]
mod tests {
    use super::*;
    use haruspex_core::job_video::VideoResult;
    use std::time::Duration;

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

    use super::super::background::tests::{ended, registry};
    use crate::tasks::{TaskFollower, TaskState};

    #[tokio::test]
    async fn a_task_runs_in_the_background_and_ends_with_its_result() {
        let (tasks, seen) = registry();
        let task = start(
            &tasks,
            "chat:c1",
            "Making Kite",
            json!({}),
            |run| async move {
                listen(
                    &run,
                    VideoUpdate::Progress(VideoProgress {
                        step: Some(1),
                        total_steps: Some(4),
                        ..VideoProgress::phase(VideoPhase::Generating)
                    }),
                );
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
