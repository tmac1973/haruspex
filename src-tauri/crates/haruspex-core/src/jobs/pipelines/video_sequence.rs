//! `video_sequence`, a port in progress. NOT at parity with
//! `src/lib/agent/jobs/types/video-sequence/` (#1541): the desktop window
//! runs this job type. `generate_video` needs a desktop window today, and
//! the clips are joined with whatever `ffmpeg` is on PATH, not the bundled one.
//! 1. One model turn plans a JSON storyboard of shots.
//! 2. `generate_video` (and `generate_speech` for narration) runs per shot.
//! 3. `storyboard.json` is written and the clips are joined into
//!    `sequence.mp4`. A run that produced no video fails.

pub mod assemble;
pub mod check;
pub mod check_stage;
pub mod config;
pub mod context;
pub mod continue_clip;
pub mod continue_prompt;
pub mod estimate;
pub mod files;
pub mod finish_stages;
pub mod generate;
pub mod generate_stage;
pub mod io;
pub mod keyframes;
pub mod keyframes_stage;
pub mod parse;
pub mod pick;
pub mod plan;
pub mod progress;
pub mod prompts;
pub mod render;
pub mod report;
pub mod sound;
pub mod speaking;
pub mod spec;
pub mod speech;
pub mod speech_stage;
pub mod stage_ask;
pub mod stage_error;
pub mod stages;
pub mod step_marks;
#[cfg(test)]
mod test_specs;
pub mod tools;
pub mod validate;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::jobs::output::{JobOutputItem, JobRunOutput};
use crate::jobs::pipelines::PipelineContext;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ShotSpec {
    #[serde(default)]
    id: String,
    prompt: String,
    #[serde(default)]
    duration_secs: Option<u32>,
    #[serde(default)]
    narration: Option<String>,
}

fn parse_shots(cfg: &Value, text: &str) -> Vec<ShotSpec> {
    if let Some(arr) = cfg.get("shots") {
        if let Ok(list) = serde_json::from_value::<Vec<ShotSpec>>(arr.clone()) {
            if !list.is_empty() {
                return list;
            }
        }
    }
    let trimmed = text.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        if let Some(arr) = v.get("shots").or(Some(&v)) {
            if let Ok(list) = serde_json::from_value::<Vec<ShotSpec>>(arr.clone()) {
                return list;
            }
        }
    }
    if let (Some(start), Some(end)) = (trimmed.find('['), trimmed.rfind(']')) {
        if end > start {
            if let Ok(list) = serde_json::from_str::<Vec<ShotSpec>>(&trimmed[start..=end]) {
                return list;
            }
        }
    }
    Vec::new()
}

pub async fn run(ctx: &PipelineContext) -> Result<JobRunOutput, String> {
    let cfg = ctx.type_config();
    let concept = cfg
        .get("concept")
        .or_else(|| cfg.get("prompt"))
        .and_then(|v| v.as_str())
        .map(String::from)
        .or_else(|| ctx.job.description.clone())
        .unwrap_or_else(|| ctx.job.name.clone());
    let output_dir = cfg
        .get("outputDir")
        .or_else(|| cfg.get("output_dir"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("video_sequence");

    let system = "You are Haruspex running a Video Sequence pipeline. Output a JSON array of timed shots `[{\"id\": \"shot_01\", \"prompt\": \"...\", \"duration_secs\": 5, \"narration\": \"...\"}]` with consistent lighting, camera, and transition continuity.";

    ctx.emit_progress("Video sequence: planning shot storyboard");
    let storyboard_reply = ctx
        .run_toolless_turn(
            "storyboard",
            system,
            format!(
                "Break this video concept into 1-4 consecutive shots as a JSON array: {concept}"
            ),
        )
        .await?;

    let shots = parse_shots(&cfg, &storyboard_reply);
    if shots.is_empty() {
        return Err("The model returned no storyboard to render.".into());
    }

    let tool_ctx = ctx.tool_exec_ctx("render_shots");
    let mut shot_results = Vec::new();
    let mut rendered_clip_paths = Vec::new();
    let mut items = Vec::new();

    for (idx, shot) in shots.iter().take(12).enumerate() {
        ctx.check_cancelled()?;
        let sid = if shot.id.trim().is_empty() {
            format!("shot_{:02}", idx + 1)
        } else {
            shot.id.clone()
        };
        ctx.emit_progress(format!(
            "Video sequence: rendering {sid} ({}/{})",
            idx + 1,
            shots.len()
        ));
        let rel_clip = format!("{output_dir}/{sid}.mp4");
        let vid_out = ctx
            .core
            .tools
            .execute(
                "generate_video",
                json!({
                    "prompt": shot.prompt,
                    "path": rel_clip,
                    "duration": shot.duration_secs.unwrap_or(5),
                }),
                &tool_ctx,
            )
            .await;

        if !vid_out.is_error {
            rendered_clip_paths.push(rel_clip.clone());
        }

        let mut speech_detail: Option<String> = None;
        if let Some(narr) = shot
            .narration
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let rel_wav = format!("{output_dir}/{sid}_narration.wav");
            let sp = ctx
                .core
                .tools
                .execute(
                    "generate_speech",
                    json!({ "text": narr, "path": rel_wav }),
                    &tool_ctx,
                )
                .await;
            speech_detail = Some(sp.content);
        }

        shot_results.push(json!({
            "id": sid,
            "prompt": shot.prompt,
            "path": rel_clip,
            "ok": !vid_out.is_error,
            "detail": vid_out.content,
            "narration_result": speech_detail,
        }));
        items.push(JobOutputItem {
            title: sid,
            url: None,
            summary: if vid_out.is_error {
                format!("Clip failed: {}", vid_out.content)
            } else {
                format!("Rendered `{rel_clip}`")
            },
        });
    }

    // Write storyboard.json + concat list and attempt ffmpeg assembly when clips exist.
    let mut assembled_video: Option<String> = None;
    if let Some(wd) = &ctx.workdir {
        if let Ok(base) = crate::tools::native::fs::resolve_path(output_dir, Some(wd)) {
            let _ = std::fs::create_dir_all(&base);
            let sb = json!({
                "job": ctx.job.name,
                "concept": concept,
                "shots": shot_results,
            });
            let _ = std::fs::write(
                base.join("storyboard.json"),
                serde_json::to_string_pretty(&sb).unwrap_or_default(),
            );
            let existing_clips: Vec<_> = rendered_clip_paths
                .iter()
                .filter_map(|rel| crate::tools::native::fs::resolve_path(rel, Some(wd)).ok())
                .filter(|p| p.is_file())
                .collect();
            if !existing_clips.is_empty() {
                let concat_list = base.join("concat.txt");
                let lines: Vec<String> = existing_clips
                    .iter()
                    .map(|p| format!("file '{}'", p.display()))
                    .collect();
                let _ = std::fs::write(&concat_list, lines.join("\n"));
                let final_out = base.join("sequence.mp4");
                if existing_clips.len() == 1 {
                    if std::fs::copy(&existing_clips[0], &final_out).is_ok() {
                        assembled_video = Some(format!("{output_dir}/sequence.mp4"));
                    }
                } else {
                    ctx.emit_progress("Video sequence: assembling final sequence with ffmpeg");
                    let ok = tokio::process::Command::new("ffmpeg")
                        .args([
                            "-y",
                            "-f",
                            "concat",
                            "-safe",
                            "0",
                            "-i",
                            &concat_list.to_string_lossy(),
                            "-c",
                            "copy",
                            &final_out.to_string_lossy(),
                        ])
                        .output()
                        .await
                        .is_ok_and(|o| o.status.success() && final_out.is_file());
                    if ok {
                        assembled_video = Some(format!("{output_dir}/sequence.mp4"));
                    }
                }
            }
        }
    }

    // The sequence is the job's product: a run with none fails, whatever
    // the storyboard says.
    if assembled_video.is_none() {
        let why = shot_results
            .iter()
            .find(|s| s["ok"] == false)
            .and_then(|s| s["detail"].as_str())
            .unwrap_or("the clips could not be joined, or the job has no working folder");
        return Err(format!(
            "No video was produced ({} of {} clip(s) rendered): {why}",
            rendered_clip_paths.len(),
            shot_results.len()
        ));
    }

    let mut md = format!(
        "# Video Sequence: {}\n\n- **Shots planned:** {}\n- **Clips rendered:** {}\n",
        ctx.job.name,
        shot_results.len(),
        rendered_clip_paths.len()
    );
    if let Some(vid) = &assembled_video {
        md.push_str(&format!("- **Assembled video:** `{vid}`\n"));
    }
    md.push_str("\n## Shots\n\n");
    for s in &shot_results {
        md.push_str(&format!(
            "- **{}** (`{}`): {} — {}\n",
            s["id"].as_str().unwrap_or("shot"),
            s["path"].as_str().unwrap_or(""),
            if s["ok"].as_bool().unwrap_or(false) {
                "OK"
            } else {
                "Error"
            },
            s["detail"].as_str().unwrap_or("")
        ));
    }

    let summary = match &assembled_video {
        Some(v) => format!(
            "Video sequence assembled ({} shot(s)) -> `{v}`.",
            rendered_clip_paths.len()
        ),
        None => format!(
            "Video sequence finished ({}/{} clip(s) rendered).",
            rendered_clip_paths.len(),
            shot_results.len()
        ),
    };

    Ok(JobRunOutput {
        kind: "video_sequence".into(),
        title: ctx.job.name.clone(),
        summary,
        markdown: md,
        items: items.iter().map(JobOutputItem::to_value).collect(),
        notebook_id: None,
    })
}
