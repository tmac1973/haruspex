//! Vision checks on seams and drift: with a model that can see, each clip
//! is put on one contact sheet beside the picture it started from and its
//! section's keyframe, and the model answers two questions through a forced
//! `submit_clip_check` call. Generate makes a failing clip once more (see
//! `make_checked`); the Check stage lists what still failed.
//!
//! Ports `src/lib/agent/jobs/types/video-sequence/check.ts`.

use std::collections::{BTreeMap, HashSet};

use super::config::VideoSequenceConfig;
use super::generate::CheckAgainst;
use super::io::{ContactSheet, RunIo};
use super::plan::GenerateItem;
use super::plan::{ClipPlan, EndRef, PlanItem, StartRef};
use super::progress::{ClipCheck, ClipProgress};
use super::prompts::{check_prompt, CheckTiles};
use super::stage_ask::StageAsk;
use super::stage_error::StageError;
use super::tools::{parse_clip_check, submit_clip_check_tool};

/// Moments of a clip to look at: its first, middle and last frames
/// (`checkTimes`).
pub fn check_times(frames: u32, fps: f64) -> [f64; 3] {
    let secs = f64::from(frames) / fps;
    [0.0, secs / 2.0, (secs - 2.0 / fps).max(0.0)]
}

/// The check, for a run whose model can see (`clipChecker`).
pub struct ClipChecker<'a> {
    asks: &'a dyn StageAsk,
    io: &'a RunIo,
    /// The plan's frame rate, for a clip that names none.
    fps: u32,
}

/// The check, or `None` when checks are off or the job's model can't see
/// (`clipChecker`).
pub fn clip_checker<'a>(
    asks: &'a dyn StageAsk,
    cfg: &VideoSequenceConfig,
    io: &'a RunIo,
    fps: u32,
) -> Option<ClipChecker<'a>> {
    (cfg.vision_checks && asks.vision()).then_some(ClipChecker { asks, io, fps })
}

impl ClipChecker<'_> {
    /// Whether `clip` (in the episode folder) continues `given` and keeps its
    /// section's look; `None` when the model could not tell.
    pub async fn check(
        &self,
        item: &GenerateItem,
        clip: &str,
        given: &CheckAgainst,
    ) -> Result<Option<ClipCheck>, StageError> {
        // A speaking window doesn't start on its portrait (S2V takes it as the
        // person, not a frame), so it is checked against it as the section's look only.
        let against = if item.audio.is_some() {
            CheckAgainst {
                start: None,
                keyframe: given.start.clone().or_else(|| given.keyframe.clone()),
            }
        } else {
            given.clone()
        };
        let mut images = Vec::new();
        if let Some(start) = &against.start {
            images.push((start.clone(), "start".to_string()));
        }
        if let Some(keyframe) = &against.keyframe {
            images.push((keyframe.clone(), "keyframe".to_string()));
        }
        let fps = f64::from(item.fps.unwrap_or(self.fps));
        let sheet = self
            .io
            .frames(clip, &check_times(item.frames, fps), &images)
            .await?;
        judge(self.asks, &sheet, item, &against).await
    }
}

/// One model turn on the sheet (`judge`).
async fn judge(
    asks: &dyn StageAsk,
    sheet: &ContactSheet,
    item: &GenerateItem,
    against: &CheckAgainst,
) -> Result<Option<ClipCheck>, StageError> {
    let n = |label: &str| {
        sheet
            .tiles
            .iter()
            .find(|t| t.label.as_deref() == Some(label))
            .map(|t| t.n)
    };
    let frames: Vec<u32> = sheet
        .tiles
        .iter()
        .filter(|t| t.label.as_deref().is_none_or(str::is_empty))
        .map(|t| t.n)
        .collect();
    if frames.len() < 3 {
        return Ok(None);
    }
    let prompt = check_prompt(&CheckTiles {
        prompt: item.prompt.clone(),
        start: against.start.as_ref().and(n("start")),
        keyframe: against.keyframe.as_ref().and(n("keyframe")),
        frames: [frames[0], frames[1], frames[2]],
    });
    let calls = asks
        .picture_turn(
            "sequence.check",
            prompt,
            &sheet.data_url,
            submit_clip_check_tool(),
        )
        .await?;
    // The last call stands, as the window's `onToolStart` keeps the last.
    Ok(calls.last().and_then(parse_clip_check))
}

/// A clip whose check still failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Flagged {
    pub id: String,
    pub problem: String,
}

/// The clips whose check still failed, in plan order (`flaggedClips`).
pub fn flagged_clips(plan: &ClipPlan, clips: &BTreeMap<String, ClipProgress>) -> Vec<Flagged> {
    plan.items
        .iter()
        .filter_map(|i| {
            let check = clips.get(i.id())?.check.as_ref()?;
            (!check.ok).then(|| Flagged {
                id: i.id().to_string(),
                problem: check
                    .problem
                    .clone()
                    .unwrap_or_else(|| "It does not match.".to_string()),
            })
        })
        .collect()
}

/// The clips to make again with `ids` (`withFollowers`): each, and every
/// clip that continues from it, since a new clip ends on a different frame.
pub fn with_followers(plan: &ClipPlan, ids: &[String]) -> Vec<String> {
    let mut out: HashSet<String> = ids.iter().cloned().collect();
    // Until nothing more is added: a transition comes before the clip it ends on.
    let mut grew = true;
    while grew {
        grew = false;
        for item in plan.generated() {
            if out.contains(&item.id) {
                continue;
            }
            let from = match &item.start {
                StartRef::LastFrameOf { id } => Some(id),
                _ => None,
            };
            let to = match &item.end {
                Some(EndRef::FirstFrameOf { id }) => Some(id),
                _ => None,
            };
            if from.is_some_and(|f| out.contains(f)) || to.is_some_and(|t| out.contains(t)) {
                out.insert(item.id.clone());
                grew = true;
            }
        }
    }
    plan.items
        .iter()
        .map(PlanItem::id)
        .filter(|id| out.contains(*id))
        .map(str::to_string)
        .collect()
}

/// One line per flagged clip, for the Check step and the report
/// (`flaggedSummary`).
pub fn flagged_summary(flagged: &[Flagged]) -> String {
    if flagged.is_empty() {
        return "Every clip passed its check.".to_string();
    }
    let one = flagged.len() == 1;
    let mut lines = vec![format!(
        "{} clip{} failed the check twice and {} kept:",
        flagged.len(),
        if one { "" } else { "s" },
        if one { "was" } else { "were" }
    )];
    lines.extend(flagged.iter().map(|f| format!("- {}: {}", f.id, f.problem)));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;

    use super::super::config::config_defaults;
    use super::super::io::fake::{run_io, FakeMedia, NoVideo};
    use super::super::plan::plan_clips;
    use super::super::progress::StepStatus;
    use super::super::stage_ask::fake::FakeAsk;
    use super::super::test_specs::{fox_spec, ltx_model};
    use super::super::tools::SUBMIT_CLIP_CHECK_TOOL;
    use super::*;
    use crate::sync_util::LockExt;

    fn cfg() -> VideoSequenceConfig {
        VideoSequenceConfig {
            episode_dir: "ep1".into(),
            ..config_defaults()
        }
    }

    #[test]
    fn look_at_the_first_middle_and_last_frames() {
        let [a, b, c] = check_times(121, 24.0);
        assert_eq!(a, 0.0);
        assert!((b - 121.0 / 48.0).abs() < 1e-9);
        assert!((c - 119.0 / 24.0).abs() < 1e-9);
    }

    #[test]
    fn are_off_without_a_model_that_can_see_or_with_checks_off() {
        let io = run_io(Arc::new(FakeMedia::default()), Arc::new(NoVideo));
        let blind = FakeAsk::default();
        assert!(clip_checker(&blind, &cfg(), &io, 24).is_none());
        let seeing = FakeAsk {
            vision: true,
            ..FakeAsk::default()
        };
        let off = VideoSequenceConfig {
            vision_checks: false,
            ..cfg()
        };
        assert!(clip_checker(&seeing, &off, &io, 24).is_none());
        assert!(clip_checker(&seeing, &cfg(), &io, 24).is_some());
    }

    #[tokio::test]
    async fn put_the_start_picture_and_keyframe_on_the_sheet_and_ask_two_questions() {
        let media = Arc::new(FakeMedia::default());
        media.answer(
            "video_frames",
            Ok(json!({
                "dataUrl": "data:image/jpeg;base64,AA",
                "tiles": [
                    { "n": 1, "label": "start" }, { "n": 2, "label": "keyframe" },
                    { "n": 3 }, { "n": 4 }, { "n": 5 }
                ]
            })),
        );
        let io = run_io(media.clone(), Arc::new(NoVideo));
        let stage = FakeAsk {
            vision: true,
            ..FakeAsk::default()
        };
        stage
            .verdicts
            .lock_or_recover()
            .push_back(json!({ "ok": false, "problem": "the fox turned grey" }));
        let check = clip_checker(&stage, &cfg(), &io, 24).unwrap();
        let plan = plan_clips(&fox_spec(), &ltx_model(), true, None);
        let item = plan.items[1].as_generate().unwrap();
        let against = CheckAgainst {
            start: Some(".haruspex/stills/snow-01-last.png".into()),
            keyframe: Some("keyframes/snow.png".into()),
        };
        let verdict = check
            .check(item, "generated/snow-02.webm", &against)
            .await
            .unwrap();
        assert_eq!(
            verdict,
            Some(ClipCheck {
                ok: false,
                problem: Some("the fox turned grey".into())
            })
        );
        let request = &media.called("video_frames")[0]["request"];
        assert_eq!(request["path"], "ep1/generated/snow-02.webm");
        assert_eq!(
            request["images"],
            json!([
                { "path": "ep1/.haruspex/stills/snow-01-last.png", "label": "start" },
                { "path": "ep1/keyframes/snow.png", "label": "keyframe" }
            ])
        );
        let turns = stage.turns.lock_or_recover();
        assert_eq!(turns[0].tool, SUBMIT_CLIP_CHECK_TOOL);
        assert_eq!(turns[0].kind, "sequence.check");
        assert_eq!(turns[0].picture, "data:image/jpeg;base64,AA");
        assert!(turns[0].prompt.contains("1. Does tile 3 continue tile 1"));
        assert!(turns[0]
            .prompt
            .contains("2. Do tiles 4 and 5 still show tile 2's subject"));
    }

    #[tokio::test]
    async fn cannot_tell_from_a_sheet_without_three_frames_or_a_turn_that_calls_nothing() {
        let media = Arc::new(FakeMedia::default());
        media.answer(
            "video_frames",
            Ok(json!({ "dataUrl": "data:image/jpeg;base64,AA", "tiles": [{ "n": 1 }, { "n": 2 }] })),
        );
        let io = run_io(media.clone(), Arc::new(NoVideo));
        let stage = FakeAsk {
            vision: true,
            ..FakeAsk::default()
        };
        let check = clip_checker(&stage, &cfg(), &io, 24).unwrap();
        let plan = plan_clips(&fox_spec(), &ltx_model(), true, None);
        let item = plan.items[1].as_generate().unwrap();
        let none = CheckAgainst::default();
        assert_eq!(check.check(item, "c.webm", &none).await, Ok(None));
        assert!(stage.turns.lock_or_recover().is_empty());
        media.answer(
            "video_frames",
            Ok(json!({ "dataUrl": "d", "tiles": [{ "n": 1 }, { "n": 2 }, { "n": 3 }] })),
        );
        assert_eq!(check.check(item, "c.webm", &none).await, Ok(None));
        assert_eq!(stage.turns.lock_or_recover().len(), 1);
    }

    #[test]
    fn list_what_still_failed_and_what_must_be_made_again_with_it() {
        let plan = plan_clips(&fox_spec(), &ltx_model(), true, None);
        let entry = |check: ClipCheck| ClipProgress {
            check: Some(check),
            ..ClipProgress::new("k", StepStatus::Done)
        };
        let clips = BTreeMap::from([
            (
                "snow-11".to_string(),
                entry(ClipCheck {
                    ok: false,
                    problem: Some("a jump".into()),
                }),
            ),
            (
                "snow-03".to_string(),
                entry(ClipCheck {
                    ok: true,
                    problem: None,
                }),
            ),
        ]);
        let flagged = flagged_clips(&plan, &clips);
        assert_eq!(
            flagged,
            [Flagged {
                id: "snow-11".into(),
                problem: "a jump".into()
            }]
        );
        assert_eq!(
            flagged_summary(&flagged),
            "1 clip failed the check twice and was kept:\n- snow-11: a jump"
        );
        // snow-11 and what continues from it: snow-12 and the transition out of snow.
        assert_eq!(
            with_followers(&plan, &["snow-11".to_string()]),
            ["snow-11", "snow-12", "join-1"]
        );
        assert_eq!(flagged_summary(&[]), "Every clip passed its check.");
    }
}
