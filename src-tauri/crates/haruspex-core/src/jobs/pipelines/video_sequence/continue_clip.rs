//! Continuing a clip from the last second of the one before, as the Generate
//! stage does it on a model that can: which kept clip a continuation goes on
//! from, what the server's refusals mean, and letting go of a kept clip once
//! it has been followed.
//!
//! Ports `src/lib/agent/jobs/types/video-sequence/continueClip.ts`.

use super::continue_prompt::guess_held;
use super::generate::{GenerateDeps, GenerateRun};
use super::plan::{GenerateItem, PlanItem};
use super::progress::StepStatus;
use crate::job_video::{HeldSpeech, VideoError};

/// How a clip joins the one before (`JoinMode`): `Continue` from its last
/// second, or `LastFrame`, from a still of its last frame (and every clip
/// that doesn't continue another).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoinMode {
    Continue,
    LastFrame,
}

/// What the stage learnt about the server during the run (`RunState`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RunState {
    /// The server refused to keep a clip: make the rest without keeping any.
    pub keep_refused: bool,
}

/// llama-toolchest's refusals of a continuation, which a last-frame start
/// avoids.
const CONTINUE_REFUSALS: [&str; 7] = [
    "source_not_found",
    "source_not_ready",
    "source_not_kept",
    "source_mismatch",
    "input_not_supported",
    "backend_unavailable",
    "bad_value",
];

/// Its refusals of a kept clip: a model or build that can't, or the format.
const KEEP_REFUSALS: [&str; 3] = ["input_not_supported", "backend_unavailable", "bad_value"];

/// What to change so the server won't refuse the same way again
/// (`refusalFix`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fix {
    LastFrame,
    NoKeep,
}

fn refusal_fix(e: &VideoError, mode: JoinMode, keep_asked: bool, state: &RunState) -> Option<Fix> {
    let code = e.code.as_deref()?;
    if mode == JoinMode::Continue && CONTINUE_REFUSALS.contains(&code) {
        return Some(Fix::LastFrame);
    }
    if !state.keep_refused && keep_asked && KEEP_REFUSALS.contains(&code) {
        return Some(Fix::NoKeep);
    }
    None
}

/// Change the job so the server won't refuse it the same way again, or say
/// it can't (`degrade`): a continuation goes by last frame, a kept clip
/// isn't kept. `place` is where the stage is, for the status line.
pub fn degrade(
    mode: &mut JoinMode,
    place: &str,
    keep_asked: bool,
    e: &VideoError,
    state: &mut RunState,
    deps: &dyn GenerateDeps,
) -> bool {
    let fix = refusal_fix(e, *mode, keep_asked, state);
    match fix {
        Some(Fix::LastFrame) => {
            *mode = JoinMode::LastFrame;
            deps.status(&format!(
                "{place} — the server can't continue it; starting from its last frame"
            ));
        }
        Some(Fix::NoKeep) => {
            state.keep_refused = true;
            deps.status(&format!(
                "{place} — the server can't keep clips; chaining by last frame"
            ));
        }
        None => {}
    }
    fix.is_some()
}

/// Let go of clip `id`'s kept latent on the server, if it has one
/// (`release`).
pub async fn release(run: &mut GenerateRun, id: &str, deps: &dyn GenerateDeps) {
    let Some(kept) = run.clips.get_mut(id).and_then(|c| c.kept.take()) else {
        return;
    };
    deps.release(&kept).await;
}

/// The kept clip a continuation goes on from, and what its last second says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub job_id: String,
    pub held: HeldSpeech,
}

/// The source a continuation can go on from, or `None` to start from its
/// last frame (`sourceOf`).
pub fn source_of(item: &GenerateItem, run: &GenerateRun, state: &RunState) -> Option<Source> {
    let continues = item.continues.as_ref()?;
    if state.keep_refused {
        return None;
    }
    let was = run.clips.get(&continues.id)?;
    if was.status != StepStatus::Done {
        return None;
    }
    let kept = was.kept.as_ref()?;
    let held = was.held.clone().unwrap_or_else(|| {
        let prompt = match run.plan.items.iter().find(|i| i.id() == continues.id) {
            Some(PlanItem::Generate(from)) => from.prompt.as_str(),
            _ => "",
        };
        guess_held(prompt, was.has_audio.unwrap_or(false))
    });
    Some(Source {
        job_id: kept.id.clone(),
        held,
    })
}
