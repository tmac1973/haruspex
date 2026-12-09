//! Reading and cutting a video project with no window open: `video_probe`,
//! `video_project_read`, `video_cut`, `video_edit`, `video_render` and
//! `video_normalize`, as the window's `src/lib/agent/tools/video.ts` runs
//! them, on Settings → Video editing as stored. [`super::video_look::HeadlessVideo`] decides when they
//! run here.

use haruspex_core::tools::{ToolDefinition, ToolMeta, ToolOutput};
use serde_json::{json, Value};

use super::video_args::{self as args, episode, text, EDIT_OPS, PRESETS};
use super::video_look::refused;
use super::video_report as report;
use crate::video::commands as video;
use crate::video::project::{ProjectOp, VideoSettings};

/// The tools this module runs.
pub const TOOLS: &[&str] = &[
    "video_probe",
    "video_project_read",
    "video_cut",
    "video_edit",
    "video_render",
    "video_normalize",
];

/// Start rendering the project in the background, for `owner` (a chat or
/// Code session, `taskOwner`): the task's card goes on the step, and its
/// notice waits for the owner when it ends.
pub async fn render(
    app: &tauri::AppHandle,
    args: &Value,
    workdir: &str,
    owner: String,
    encoder: String,
    settings: VideoSettings,
) -> ToolOutput {
    use tauri::Manager;
    let (Some(tasks), Some(videos)) = (
        super::background::registry(app),
        app.try_state::<crate::video::tasks::VideoTasks>(),
    ) else {
        return refused("Rendering isn't available while Haruspex is starting.");
    };
    let request = crate::video::tasks::RenderRequest {
        working_dir: workdir.into(),
        episode: episode(args),
        project: text(args, "project"),
        owner,
        encoder,
        settings,
    };
    match crate::video::tasks::start_render(tasks, videos.inner().clone(), request).await {
        Ok(task) => {
            let text = format!(
                "Rendering started (task {}). A message will arrive in this conversation when it \
                 finishes, with the file and a check of its length and loudness. Do not poll; carry on or end your turn.",
                task.id
            );
            super::background::started_output(&task, text)
        }
        Err(e) => refused(&e),
    }
}

/// Run one of [`TOOLS`] but `video_render` in `workdir`.
pub async fn execute(
    name: &str,
    args: &Value,
    workdir: &str,
    settings: VideoSettings,
) -> ToolOutput {
    let done = match name {
        "video_probe" => probe(args, workdir, &settings).await,
        "video_project_read" => read(args, workdir).await,
        "video_cut" => cut(args, workdir, settings).await,
        "video_edit" => match args::parse_op(args) {
            Ok(op) => apply(args, workdir, op, settings).await,
            Err(e) => Err(e),
        },
        "video_normalize" => apply(args, workdir, ProjectOp::Normalize, settings).await,
        _ => Err(format!("{name} is not run here.")),
    };
    match done {
        Ok(text) => ToolOutput::ok(text),
        Err(e) => refused(&e),
    }
}

async fn probe(args: &Value, workdir: &str, settings: &VideoSettings) -> Result<String, String> {
    let episode = episode(args);
    let found =
        video::video_probe_folder(workdir.into(), episode.clone(), settings.overrides.clone())
            .await?;
    Ok(report::probe_report(&episode, &found, settings))
}

async fn read(args: &Value, workdir: &str) -> Result<String, String> {
    let project = text(args, "project");
    let summary =
        video::video_project_summary(workdir.into(), episode(args), project.clone()).await?;
    let text = report::summary_report(&summary);
    if args.get("transcript").and_then(Value::as_bool) != Some(true) {
        return Ok(text);
    }
    let t = video::video_project_transcript(workdir.into(), episode(args), project)?;
    let from = args
        .get("transcript_from")
        .and_then(args::parse_time)
        .unwrap_or(0.0);
    let speech =
        report::timeline_transcript_report(&t, from, &summary.items, report::TRANSCRIPT_CAP);
    Ok(format!("{text}\n\n{speech}"))
}

async fn cut(args: &Value, workdir: &str, settings: VideoSettings) -> Result<String, String> {
    let spec = args::parse_cut(args)?;
    let result = video::video_project_cut(workdir.into(), episode(args), spec, settings).await?;
    Ok(report::cut_report(&result))
}

async fn apply(
    args: &Value,
    workdir: &str,
    op: ProjectOp,
    settings: VideoSettings,
) -> Result<String, String> {
    let result = video::video_project_op(
        workdir.into(),
        episode(args),
        text(args, "project"),
        op,
        settings,
    )
    .await?;
    Ok(report::cut_report(&result))
}

fn tool(
    name: &str,
    description: &str,
    parameters: Value,
    parallel_safe: bool,
) -> (ToolDefinition, ToolMeta) {
    (
        ToolDefinition::function(name, description, parameters),
        ToolMeta {
            name: name.into(),
            family: "video".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe,
        },
    )
}

fn episode_param() -> Value {
    json!({
        "type": "string",
        "description": "The episode folder, relative to the working folder (e.g. \"ep012\"). Empty when the working folder is the episode."
    })
}

fn project_param() -> Value {
    json!({
        "type": "string",
        "description": "The project file, a Shotcut .mlt or a Kdenlive .kdenlive, relative to the working folder. Omit to use the episode's project (the last one cut, the only one in the episode folder, or one in the working folder ending in the episode number)."
    })
}

/// `FRAME_PARAMS`, `FIT_PARAMS` and `GAIN_RANGE_PARAMS` and the like, merged
/// into `into`.
fn merge(into: &mut Value, more: Value) {
    if let (Some(into), Value::Object(more)) = (into.as_object_mut(), more) {
        into.extend(more);
    }
}

fn frame_params() -> Value {
    json!({
        "in_frame": {
            "type": "integer",
            "description": "Instead of in_secs: the first frame shown, from 0, at the project's frame rate."
        },
        "out_frame": { "type": "integer", "description": "Instead of out_secs: the last frame shown." }
    })
}

fn fit_params() -> Value {
    json!({
        "fit": {
            "type": "string",
            "enum": ["letterbox", "fill", "crop"],
            "description": "How the picture fills a frame of another shape: letterbox (the whole picture, with bars; the default), fill (edge to edge, the spare cut off around the centre), or crop (the region in crop)."
        },
        "crop": {
            "type": "object",
            "description": "With fit crop: the region kept, as fractions 0–1 of the source picture.",
            "properties": {
                "x": { "type": "number" },
                "y": { "type": "number" },
                "w": { "type": "number" },
                "h": { "type": "number" }
            }
        }
    })
}

fn gain_range_params() -> Value {
    json!({
        "range_from": {
            "type": "string",
            "description": "gain_range: where it starts in the clip's own time, e.g. \"0:12.4\"."
        },
        "range_to": { "type": "string", "description": "gain_range: where it ends." },
        "gain_db": {
            "type": "number",
            "description": "gain_range: the gain over it, -70 (mute) to +20 dB. Default -70."
        }
    })
}

fn item_ranges_params() -> Value {
    json!({
        "speed": {
            "type": "number",
            "description": "How fast it plays, 0.25–4 (1 is its own speed); its sound keeps its pitch."
        },
        "hold_after_secs": {
            "type": "number",
            "description": "Hold its last frame this long after it, up to 60 s."
        },
        "gain_ranges": {
            "type": "array",
            "description": "Gains over stretches of its sound, in its own time, replacing those set before: [{from, to, gain_db}]; gain_db -70 mutes.",
            "items": {
                "type": "object",
                "properties": {
                    "from": { "type": "string" },
                    "to": { "type": "string" },
                    "gain_db": { "type": "number" }
                }
            }
        }
    })
}

fn cut_item() -> Value {
    let mut properties = json!({
        "index": {
            "type": "integer",
            "description": "A clip already in the cut, by its number from video_project_read: the cut as it is now, before intro and outro are added."
        },
        "path": {
            "type": "string",
            "description": "A new clip, relative to the working folder, as video_probe lists it."
        },
        "in_secs": {
            "type": "number",
            "description": "Start this far into the clip. Default: its start, or its current trim."
        },
        "out_secs": {
            "type": "number",
            "description": "Stop this far into the clip. Default: its end, or its current trim."
        }
    });
    merge(&mut properties, frame_params());
    merge(
        &mut properties,
        json!({
            "crossfade_secs": {
                "type": "number",
                "description": "A crossfade into this clip, 0–3 s; overrides crossfade_secs below."
            }
        }),
    );
    merge(&mut properties, fit_params());
    merge(&mut properties, item_ranges_params());
    json!({ "type": "object", "properties": properties })
}

/// `EDIT_PROPERTIES`, with the episode and project.
fn edit_properties() -> Value {
    let mut properties = json!({
        "episode": episode_param(),
        "project": project_param(),
        "op": { "type": "string", "enum": EDIT_OPS },
        "index": {
            "type": "integer",
            "description": "The clip, from 1. remove_silences: omit for every clip."
        },
        "in_secs": { "type": "number", "description": "trim: start this far into the clip." },
        "out_secs": { "type": "number", "description": "trim: stop this far into the clip." }
    });
    merge(&mut properties, frame_params());
    merge(&mut properties, fit_params());
    merge(&mut properties, gain_range_params());
    merge(
        &mut properties,
        json!({
            "to": { "type": "integer", "description": "move: its new position, from 1." },
            "secs": { "type": "number", "description": "hold: how long to hold the frame, up to 60 s." },
            "speed": {
                "type": "number",
                "description": "speed: how fast it plays, 0.25–4 (1 is its own); its sound keeps its pitch, and in and out stay in its own time."
            },
            "end": {
                "type": "string",
                "enum": ["first", "last"],
                "description": "hold: its first frame before it, or its last after it (the default). Ignored with at."
            },
            "at": {
                "type": "string",
                "description": "hold: instead, the frame at this time in the clip's own time; the clip splits around the hold."
            },
            "ranges": {
                "type": "array",
                "description": "remove_ranges: stretches to cut, in the clip's own time (as video_transcribe and video_silences give it), e.g. a retake.",
                "items": {
                    "type": "object",
                    "properties": { "from": { "type": "string" }, "to": { "type": "string" } }
                }
            },
            "min_secs": {
                "type": "number",
                "description": "remove_silences: shortest silence to cut. Default 1.5."
            },
            "path": {
                "type": "string",
                "description": "add_audio: a sound file, relative to the working folder, to put on the audio tracks."
            },
            "start": {
                "type": "string",
                "description": "add_audio: where it starts in the video (the cut's time), e.g. \"1:04.2\"."
            },
            "lufs": {
                "type": "number",
                "description": "add_audio: how loud to make it, -40 to -10. Default -14, for speech."
            },
            "pad_secs": {
                "type": "number",
                "description": "remove_silences: quiet kept at each side of a cut. Default 0.25."
            }
        }),
    );
    properties
}

/// The window's schemas for the six tools.
pub fn definitions() -> Vec<(ToolDefinition, ToolMeta)> {
    vec![
        tool(
            "video_probe",
            "List an episode's video and audio clips with length, size, frame rate and codecs. Looks in the folder and one level of subfolders.",
            json!({ "type": "object", "properties": { "episode": episode_param() } }),
            true,
        ),
        tool(
            "video_project_read",
            "Read an episode's project (Shotcut or Kdenlive): the main track's clips in order (numbered from 1) with their trims, the sound on the audio tracks under the picture, and what is on other tracks.",
            json!({
                "type": "object",
                "properties": {
                    "episode": episode_param(),
                    "project": project_param(),
                    "transcript": {
                        "type": "boolean",
                        "description": "Also give the cut's speech in the video's own time, from the clips' transcripts (video_transcribe makes them)."
                    },
                    "transcript_from": {
                        "type": "string",
                        "description": "With transcript: start the speech here, in the video's time (e.g. \"14:31.2\"), to read on where a long one was cut."
                    }
                }
            }),
            true,
        ),
        tool(
            "video_cut",
            "Set the main track (V1) of the project to these clips, end to end, in order, and optionally the audio tracks under the picture: a voiceover or music bed at a chosen time. Makes the project if there is none, for the editor in Settings → Video editing unless editor says otherwise. Clips already in the cut are kept by index with their effects; other video tracks are left alone. The user can open the project in its editor and change it too.",
            json!({
                "type": "object",
                "properties": {
                    "episode": episode_param(),
                    "project": project_param(),
                    "items": {
                        "type": "array",
                        "description": "The clips in order. Leave out the intro and outro; use those parameters.",
                        "items": cut_item()
                    },
                    "audio": {
                        "type": "array",
                        "description": "Sound under the picture (a voiceover, music), on the audio tracks instead of after the clips: everything they should hold, replacing what is there. Omit to keep what is there, moved with the clips it starts over. Sounds that overlap go on separate tracks.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "index": {
                                    "type": "integer",
                                    "description": "A sound already on the audio tracks, by its number from video_project_read."
                                },
                                "path": {
                                    "type": "string",
                                    "description": "A new sound file, relative to the working folder."
                                },
                                "at": {
                                    "type": "string",
                                    "description": "Where it starts in the video, e.g. \"0:12.5\" or 12.5. Default 0:00."
                                },
                                "in_secs": { "type": "number", "description": "Start this far into the file." },
                                "out_secs": { "type": "number", "description": "Stop this far into the file." },
                                "lufs": {
                                    "type": "number",
                                    "description": "How loud to make it, -40 to -10. Default -14 for speech; about -30 for music under speech."
                                }
                            }
                        }
                    },
                    "intro": {
                        "type": "string",
                        "description": "\"settings\" for the intro in Settings → Video editing, or a file path. Omit for none."
                    },
                    "outro": {
                        "type": "string",
                        "description": "\"settings\" for the outro in Settings → Video editing, or a file path. Omit for none."
                    },
                    "preset": {
                        "type": "string",
                        "enum": PRESETS,
                        "description": "Format for a new project. Default from Settings → Video editing."
                    },
                    "editor": {
                        "type": "string",
                        "enum": ["shotcut", "kdenlive"],
                        "description": "Editor for a new project. Default from Settings → Video editing."
                    },
                    "crossfade_secs": {
                        "type": "number",
                        "description": "A crossfade at every join, 0–3 s. Default 0: hard cuts."
                    },
                    "normalize": {
                        "type": "boolean",
                        "description": "Even out each clip's sound, and each audio-track sound, to YouTube's -14 LUFS (or its lufs). Default true."
                    }
                },
                "required": ["items"]
            }),
            false,
        ),
        tool(
            "video_edit",
            "Change one clip on the main track: trim its start or end, set how its picture fits the frame, mute or change the gain of a stretch of its sound (gain_range), hold a frame of it (hold), change its speed (speed), remove it, or move it; or put a sound on the audio tracks at a time in the video (add_audio, no index). Clips are numbered from 1 as video_project_read lists them; later clips close up behind a change, and sound on the audio tracks moves with the clip it starts over.",
            json!({ "type": "object", "properties": edit_properties(), "required": ["op"] }),
            false,
        ),
        tool(
            "video_render",
            "Render an episode's project to an MP4 for YouTube in the background, in the project's format. Returns at once; a message arrives in this conversation when it finishes.",
            json!({
                "type": "object",
                "properties": { "episode": episode_param(), "project": project_param() }
            }),
            false,
        ),
        tool(
            "video_normalize",
            "Measure every clip on the main track and every sound on the audio tracks again, and set their gain so the video sounds even at YouTube's -14 LUFS (a sound set to its own lufs keeps it). Use it when a render's check reports the loudness is off.",
            json!({
                "type": "object",
                "properties": { "episode": episode_param(), "project": project_param() }
            }),
            false,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_schemas_are_the_window_s() {
        let defs = definitions();
        let names: Vec<_> = defs.iter().map(|(_, m)| m.name.as_str()).collect();
        assert_eq!(names, TOOLS);
        assert!(defs.iter().all(|(_, m)| m.family == "video"));
        let edit = serde_json::to_value(&defs[3].0).unwrap();
        let props = &edit["function"]["parameters"]["properties"];
        for key in [
            "op",
            "index",
            "in_frame",
            "fit",
            "crop",
            "range_from",
            "ranges",
            "pad_secs",
        ] {
            assert!(props.get(key).is_some(), "video_edit lacks {key}");
        }
        assert_eq!(
            props["op"]["enum"].as_array().unwrap().len(),
            EDIT_OPS.len()
        );
        let cut = serde_json::to_value(&defs[2].0).unwrap();
        let item = &cut["function"]["parameters"]["properties"]["items"]["items"]["properties"];
        for key in [
            "index",
            "path",
            "in_frame",
            "crossfade_secs",
            "fit",
            "speed",
            "gain_ranges",
        ] {
            assert!(item.get(key).is_some(), "a cut item lacks {key}");
        }
    }

    #[tokio::test]
    async fn bad_arguments_never_reach_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let wd = dir.path().to_string_lossy();
        let out = execute(
            "video_cut",
            &json!({ "items": [{}] }),
            &wd,
            VideoSettings::default(),
        )
        .await;
        assert!(out.is_error);
        assert!(out.content.contains("exactly one of index"));
        let out = execute(
            "video_edit",
            &json!({ "op": "split", "index": 1 }),
            &wd,
            VideoSettings::default(),
        )
        .await;
        assert!(out.content.contains("op must be trim, fit"));
    }

    #[tokio::test]
    async fn a_project_error_reaches_the_model_as_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let wd = dir.path().to_string_lossy();
        let out = execute(
            "video_project_read",
            &json!({ "episode": "ep99" }),
            &wd,
            VideoSettings::default(),
        )
        .await;
        assert!(out.is_error);
        let error: Value = serde_json::from_str(&out.content).unwrap();
        assert!(error["error"].as_str().is_some_and(|e| !e.is_empty()));
    }
}
