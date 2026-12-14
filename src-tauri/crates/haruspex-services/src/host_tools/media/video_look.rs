//! Looking at footage with no window open: `video_scenes`, `video_frames`,
//! `video_still` and `video_thumbnail`, as the window's tools
//! (`src/lib/agent/tools/video-frames.ts`, `video-thumbnail.ts`) run them.
//!
//! The window offers its video tools in Chat and the Code tab, with a working
//! folder. A turn no window started (from a browser over Remote control) gets
//! these instead, by the same rules, with the same words, on Settings →
//! Video editing as stored. A window that is attached answers them itself.
//! The same rules cover reading, cutting and rendering a project
//! ([`super::video_project`]), its speech ([`super::video_speech`]) and
//! speech edits and saved voices ([`super::video_speech_edits`]).

use haruspex_core::db::{InstanceDb, UserDb};
use haruspex_core::tools::{
    ModelImage, ToolDefinition, ToolExecContext, ToolMeta, ToolModeProfile, ToolOutput,
};
use serde_json::{json, Value};

use super::job_media::video_settings;
use super::video_args::{episode, number, parse_time, text};
use super::video_report::format_time;
use super::MediaHost;
use crate::video::ops::{
    self as video, ContactSheet, FrameRequest, StillRequest, ThumbnailWritten,
};

/// The tools this module runs.
pub const TOOLS: &[&str] = &[
    "video_scenes",
    "video_frames",
    "video_still",
    "video_thumbnail",
];

/// The most frames one sheet holds (`MAX_FRAMES`).
const MAX_FRAMES: usize = 16;

/// The size a thumbnail is drawn at before it is fitted to 1280×720.
const DRAW_SIZE: (u32, u32) = (1344, 768);

/// Text the model asks to put on a thumbnail, which Haruspex never draws.
const TEXT_ARGS: &[&str] = &["title", "text", "caption", "overlay"];

/// The look tools, for turns with no window.
#[derive(Clone)]
pub struct HeadlessVideo {
    host: MediaHost,
    db: InstanceDb,
}

impl HeadlessVideo {
    pub fn new(host: MediaHost, db: InstanceDb) -> Self {
        Self { host, db }
    }

    /// Their schemas, the window's.
    pub fn definitions(&self) -> Vec<(ToolDefinition, ToolMeta)> {
        let mut tools = definitions();
        tools.extend(super::video_project::definitions());
        tools.extend(super::video_speech::definitions());
        tools.extend(super::video_speech_edits::definitions());
        tools
    }

    /// Run `name` here, or `None` to leave it to the window (whenever one is
    /// attached) or to no one: the window offers these only in Chat and the
    /// Code tab, with a working folder.
    pub async fn execute(
        &self,
        name: &str,
        args: &Value,
        ctx: &ToolExecContext,
    ) -> Option<ToolOutput> {
        // As the turn's user: their caches, voices and background tasks.
        let this = HeadlessVideo {
            host: self.host.for_turn(ctx),
            db: self.db.clone(),
        };
        this.execute_as_user(name, args, ctx).await
    }

    async fn execute_as_user(
        &self,
        name: &str,
        args: &Value,
        ctx: &ToolExecContext,
    ) -> Option<ToolOutput> {
        let speech = super::video_speech::TOOLS.contains(&name);
        let edits = super::video_speech_edits::TOOLS.contains(&name);
        let project = super::video_project::TOOLS.contains(&name);
        if !TOOLS.contains(&name) && !project && !speech && !edits {
            return None;
        }
        if ctx.external.as_ref().is_some_and(|ext| ext.supports(name)) {
            return None;
        }
        if !matches!(ctx.profile, ToolModeProfile::Chat | ToolModeProfile::Code) {
            return Some(ToolOutput::err(format!(
                "Error: '{name}' is only for a chat or a Code session."
            )));
        }
        let Some(workdir) = ctx
            .workdir
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
        else {
            return Some(ToolOutput::err(
                "Error: this tool requires an active workspace directory",
            ));
        };
        if edits {
            let run = super::video_speech_edits::Run {
                host: &self.host,
                workdir: &workdir,
                settings: video_settings(&self.db),
                ctx,
            };
            return Some(super::video_speech_edits::execute(name, args, run).await);
        }
        if speech {
            let run = super::video_speech::Run {
                host: &self.host,
                workdir: &workdir,
                settings: video_settings(&self.db),
                cancel: &ctx.cancel,
            };
            return Some(super::video_speech::execute(name, args, run).await);
        }
        if project {
            let settings = video_settings(&self.db);
            if name == "video_render" {
                let (chat, code) = super::owner_of(ctx);
                let owner = super::background::owner_key(chat.as_deref(), code.as_deref())
                    .unwrap_or_default();
                let encoder = super::text_setting(&self.db, "videoEncoder");
                return Some(
                    super::video_project::render(
                        &self.host, args, &workdir, owner, encoder, settings,
                    )
                    .await,
                );
            }
            return Some(super::video_project::execute(name, args, &workdir, settings).await);
        }
        let look = Look {
            workdir,
            vision: ctx.descriptor.as_ref().is_none_or(|d| d.vision),
        };
        Some(match name {
            "video_scenes" => self.scenes(args, &look).await,
            "video_frames" => self.frames(args, &look).await,
            "video_still" => match super::user_of(ctx) {
                Ok(user) => self.still(args, &look, &user).await,
                Err(e) => refused(&e),
            },
            _ => self.thumbnail(args, &look, ctx).await,
        })
    }

    async fn scenes(&self, args: &Value, look: &Look) -> ToolOutput {
        let Some(path) = text(args, "path") else {
            return refused("video_scenes needs \"path\", a clip.");
        };
        let threshold = number(args.get("threshold")).unwrap_or(0.3);
        let found = video::video_scenes(
            look.workdir.clone(),
            path.clone(),
            threshold,
            video_settings(&self.db),
        )
        .await;
        match found {
            Err(e) => refused(&e),
            Ok(found) if found.cuts.is_empty() => {
                ToolOutput::ok(format!("No shot changes found in {path}."))
            }
            Ok(found) => {
                let list = found
                    .cuts
                    .iter()
                    .map(|c| format_time(*c))
                    .collect::<Vec<_>>();
                let more = if found.capped {
                    " (more were found; raise threshold to see fewer)"
                } else {
                    ""
                };
                ToolOutput::ok(format!(
                    "{} shot changes in {path}, in the clip's own time{more}:\n{}",
                    found.cuts.len(),
                    list.join(", ")
                ))
            }
        }
    }

    async fn frames(&self, args: &Value, look: &Look) -> ToolOutput {
        if !look.vision {
            return refused("This model can’t see images, so a contact sheet would not help.");
        }
        let request = match parse_frames(args) {
            Ok(r) => r,
            Err(e) => return refused(&e),
        };
        let label = if request.timeline_times.is_some() {
            "the cut".to_string()
        } else {
            request.path.clone().unwrap_or_else(|| "the clip".into())
        };
        let sheet = video::video_frames(
            look.workdir.clone(),
            episode(args),
            request,
            video_settings(&self.db),
        )
        .await;
        match sheet {
            Ok(sheet) => frames_answer(&sheet, &label),
            Err(e) => refused(&e),
        }
    }

    async fn still(&self, args: &Value, look: &Look, user: &UserDb) -> ToolOutput {
        let request = match parse_still(args) {
            Ok(r) => r,
            Err(e) => return refused(&e),
        };
        let which = match request.which.as_str() {
            "time" => format!("at {}", format_time(request.at_secs.unwrap_or(0.0))),
            other => other.to_string(),
        };
        let made = video::still_extract(
            look.workdir.clone(),
            episode(args),
            request,
            video_settings(&self.db),
            |hash| video::cached_clip(user, self.host.audio_dir(), hash),
        )
        .await;
        let made = match made {
            Ok(m) => m,
            Err(e) => return refused(&e),
        };
        // Only where generate_video is offered: a video model is on.
        let hint = if super::video::backends_on(&self.db).is_empty() {
            ""
        } else {
            " Use it as start_image or end_image in generate_video."
        };
        let shows = if look.vision {
            " A preview follows."
        } else {
            ""
        };
        let content = format!(
            "Saved the {which} frame as {} ({}×{}).{hint}{shows}",
            made.path, made.width, made.height
        );
        shown(content, look.vision, &made.path, made.preview_data_url)
    }

    async fn thumbnail(&self, args: &Value, look: &Look, ctx: &ToolExecContext) -> ToolOutput {
        if let Some(key) = TEXT_ARGS.iter().find(|k| text(args, k).is_some()) {
            return refused(&format!(
                "video_thumbnail has no \"{key}\": Haruspex puts no text on a thumbnail. To have one drawn in, use from: \"generate\" and say the words in the prompt."
            ));
        }
        let written = if args.get("from").and_then(Value::as_str) == Some("generate") {
            self.drawn(args, look, ctx).await
        } else {
            self.of_frame(args, look).await
        };
        match written {
            Ok(w) => {
                let content = format!(
                    "Thumbnail saved: {} (1280×720, {} KB).",
                    w.path,
                    (w.bytes as f64 / 1024.0).round()
                );
                shown(content, look.vision, &w.path, w.data_url)
            }
            Err(e) => refused(&e),
        }
    }

    async fn of_frame(&self, args: &Value, look: &Look) -> Result<ThumbnailWritten, String> {
        let source = text(args, "source");
        let at = args
            .get("at")
            .and_then(parse_time)
            .ok_or("A frame thumbnail needs \"at\", e.g. \"4:10\".")?;
        let (at, timeline_at) = if source.is_some() {
            (Some(at), None)
        } else {
            (None, Some(at))
        };
        video::video_thumbnail_from_frame(
            look.workdir.clone(),
            episode(args),
            text(args, "project"),
            source,
            at,
            timeline_at,
            args.get("fit").and_then(Value::as_str) == Some("contain"),
            text(args, "name"),
            video_settings(&self.db),
        )
        .await
    }

    async fn drawn(
        &self,
        args: &Value,
        look: &Look,
        ctx: &ToolExecContext,
    ) -> Result<ThumbnailWritten, String> {
        use base64::Engine;
        let prompt = text(args, "prompt").ok_or("A generated thumbnail needs \"prompt\".")?;
        let entries = super::image::entries_with_keys(&self.db).await;
        if entries.iter().all(|e| e.disabled) {
            return Err(
                "Image generation is off. The user can add an image model in Settings → Image generation."
                    .into(),
            );
        }
        let image_args = super::image::ImageArgs {
            prompt,
            width: DRAW_SIZE.0,
            height: DRAW_SIZE.1,
            transparent: false,
            path: String::new(),
            overwrite: false,
            model: String::new(),
            negative_prompt: String::new(),
            checkpoint: String::new(),
            sampler: None,
            loras: Vec::new(),
            seamless: false,
            edit: Vec::new(),
            mask: None,
            inpaint: None,
        };
        let env = super::image::app_env(&self.host, &self.db);
        let made = super::image::route(
            &entries,
            &image_args,
            super::image::random_seed(),
            &ctx.cancel,
            &env,
        )
        .await?;
        video::video_thumbnail_from_image(
            look.workdir.clone(),
            episode(args),
            text(args, "project"),
            base64::engine::general_purpose::STANDARD.encode(&made.bytes),
            args.get("fit").and_then(Value::as_str) == Some("contain"),
            text(args, "name"),
        )
    }
}

/// What the call runs in.
struct Look {
    workdir: String,
    /// The turn's model can see images.
    vision: bool,
}

/// A refusal as the window words one: `{"error": …}`.
pub fn refused(message: &str) -> ToolOutput {
    ToolOutput::err(json!({ "error": message }).to_string())
}

/// An answer with its picture on the step, and for a model that sees, in
/// what it reads next.
fn shown(content: String, vision: bool, label: &str, data_url: String) -> ToolOutput {
    let mut out = ToolOutput::ok(content);
    out.images = vec![data_url.clone()];
    if vision {
        out.model_images = vec![ModelImage {
            label: label.to_string(),
            data_url,
        }];
    }
    out
}

fn frames_answer(sheet: &ContactSheet, label: &str) -> ToolOutput {
    let lines: Vec<String> = sheet
        .tiles
        .iter()
        .map(|t| {
            let at = t
                .timeline_secs
                .map(|s| format!("{} in the cut, ", format_time(s)))
                .unwrap_or_default();
            format!("{}: {at}{} at {}", t.n, t.path, format_time(t.source_secs))
        })
        .collect();
    let content = format!(
        "A sheet of {} numbered frames follows, left to right, top to bottom:\n{}",
        sheet.tiles.len(),
        lines.join("\n")
    );
    shown(
        content,
        true,
        &format!("frames of {label}"),
        sheet.data_url.clone(),
    )
}

fn times(v: Option<&Value>) -> Option<Vec<f64>> {
    let list = v?.as_array()?;
    list.iter().map(parse_time).collect()
}

/// The arguments as one of the three ways to pick frames (`parseFrames`).
pub fn parse_frames(args: &Value) -> Result<FrameRequest, String> {
    let path = text(args, "path");
    let at = times(args.get("times"));
    let every = number(args.get("every_secs"));
    let timeline = times(args.get("timeline_times"));
    let too_many = format!("At most {MAX_FRAMES} frames fit on a sheet.");
    let none = FrameRequest {
        path: None,
        times: None,
        every_secs: None,
        timeline_times: None,
        project: None,
        images: None,
    };
    match (&path, &at, every, &timeline) {
        (Some(_), Some(at), None, _) if !at.is_empty() => {
            if at.len() > MAX_FRAMES {
                return Err(too_many);
            }
            Ok(FrameRequest {
                path,
                times: Some(at.clone()),
                ..none
            })
        }
        (Some(_), None, Some(every), _) if every > 0.0 => Ok(FrameRequest {
            path,
            every_secs: Some(every),
            ..none
        }),
        (None, _, _, Some(timeline)) if !timeline.is_empty() => {
            if timeline.len() > MAX_FRAMES {
                return Err(too_many);
            }
            Ok(FrameRequest {
                timeline_times: Some(timeline.clone()),
                project: text(args, "project"),
                ..none
            })
        }
        _ => Err("Give path with times or every_secs, or timeline_times for the cut (and only one of those).".into()),
    }
}

/// The arguments as a still request (`parseStill`).
pub fn parse_still(args: &Value) -> Result<StillRequest, String> {
    let path = text(args, "path");
    let video = text(args, "video");
    if path.is_none() == video.is_none() {
        return Err("Give either path (a clip in the working folder) or video, not both.".into());
    }
    let hash = video
        .as_deref()
        .and_then(super::video_upscale::hash_of)
        .map(String::from);
    if video.is_some() && hash.is_none() {
        return Err("video must be a haruspex-video:// URL from this conversation.".into());
    }
    let at = text(args, "at").unwrap_or_else(|| "last".into());
    let out = text(args, "save_as");
    let request = |which: &str, at_secs: Option<f64>| StillRequest {
        path: path.clone(),
        video_hash: hash.clone(),
        which: which.into(),
        at_secs,
        out: out.clone(),
    };
    if at == "last" || at == "first" {
        return Ok(request(&at, None));
    }
    match parse_time(&Value::String(at)) {
        Some(secs) => Ok(request("time", Some(secs))),
        None => Err("at is \"first\", \"last\" or a time such as \"0:04.5\".".into()),
    }
}

fn tool(name: &str, description: &str, parameters: Value) -> (ToolDefinition, ToolMeta) {
    (
        ToolDefinition::function(name, description, parameters),
        ToolMeta {
            name: name.into(),
            family: "video".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: true,
        },
    )
}

/// The window's schemas for the four tools.
fn definitions() -> Vec<(ToolDefinition, ToolMeta)> {
    vec![
        tool(
            "video_scenes",
            "List where a clip's picture changes shot, in the clip's own time.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "The clip, relative to the working folder." },
                    "threshold": { "type": "number", "description": "How big a change counts, 0.05–0.95. Default 0.3; higher finds fewer." }
                },
                "required": ["path"]
            }),
        ),
        tool(
            "video_frames",
            "See frames of footage as one numbered contact sheet (up to 16): from a clip at given times or evenly spaced, or from the cut at times in the video.",
            json!({
                "type": "object",
                "properties": {
                    "episode": { "type": "string", "description": "The episode folder, for timeline_times. Empty when the working folder is the episode." },
                    "path": { "type": "string", "description": "A clip, relative to the working folder." },
                    "times": { "type": "array", "items": { "type": "string" }, "description": "With path: moments in the clip, e.g. \"0:30\", \"12:05\"." },
                    "every_secs": { "type": "number", "description": "With path: a frame every this many seconds (16 at most)." },
                    "timeline_times": { "type": "array", "items": { "type": "string" }, "description": "Instead of path: moments in the cut, in the video's time." },
                    "project": { "type": "string", "description": "With timeline_times: the project file (.mlt or .kdenlive), if not the episode’s." }
                }
            }),
        ),
        tool(
            "video_still",
            "Save one frame of a clip at full size as a PNG: the true last frame (default), the first, or one at a time. Use the last frame as start_image to continue a generated clip.",
            json!({
                "type": "object",
                "properties": {
                    "episode": { "type": "string", "description": "The episode folder the still is saved in. Empty when the working folder is the episode." },
                    "path": { "type": "string", "description": "A clip, relative to the working folder." },
                    "video": { "type": "string", "description": "Instead of path: a generated clip’s haruspex-video:// URL." },
                    "at": { "type": "string", "description": "\"last\" (default), \"first\", or a time in the clip such as \"0:04.5\"." },
                    "save_as": { "type": "string", "description": "A .png path in the episode folder. Default <episode>/.haruspex/stills/." }
                }
            }),
        ),
        tool(
            "video_thumbnail",
            "Make the episode's YouTube thumbnail (1280×720 JPEG): from a frame of a clip, a render or the cut, or drawn by the image backend from a prompt. Haruspex adds no text; an image model can draw a short title into the picture.",
            json!({
                "type": "object",
                "properties": {
                    "episode": { "type": "string", "description": "The episode folder. Empty when the working folder is the episode." },
                    "project": { "type": "string", "description": "The project file (.mlt or .kdenlive), if not the episode’s." },
                    "from": { "type": "string", "enum": ["frame", "generate"] },
                    "source": { "type": "string", "description": "frame: a clip or render, relative to the working folder. Omit for the cut." },
                    "at": { "type": "string", "description": "frame: required, the moment (e.g. \"4:10\"), in the source’s time (or the video’s, for the cut)." },
                    "prompt": { "type": "string", "description": "generate: what to draw." },
                    "fit": { "type": "string", "enum": ["cover", "contain"], "description": "cover (default) fills and crops; contain fits inside black bars." },
                    "name": { "type": "string", "description": "A file name. Default: <project>.thumbnail.jpg in the episode folder." }
                },
                "required": ["from"]
            }),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_as_the_window_reads_them() {
        assert_eq!(parse_time(&json!(75)), Some(75.0));
        assert_eq!(parse_time(&json!("75")), Some(75.0));
        assert_eq!(parse_time(&json!("1:15")), Some(75.0));
        assert_eq!(parse_time(&json!("1:15.5")), Some(75.5));
        assert_eq!(parse_time(&json!("0:01:15")), Some(75.0));
        assert_eq!(parse_time(&json!("12:05")), Some(725.0));
        assert_eq!(parse_time(&json!("1:5")), Some(65.0));
        assert_eq!(parse_time(&json!("1:155")), None);
        assert_eq!(parse_time(&json!("soon")), None);
        assert_eq!(parse_time(&json!("1:2:3:4")), None);
        assert_eq!(parse_time(&json!(":30")), None);
    }

    #[test]
    fn times_are_said_to_a_tenth() {
        assert_eq!(format_time(0.0), "0:00.0");
        assert_eq!(format_time(62.5), "1:02.5");
        assert_eq!(format_time(59.96), "1:00.0");
        assert_eq!(format_time(-3.0), "0:00.0");
    }

    #[test]
    fn frames_are_picked_one_way_only() {
        let r = parse_frames(&json!({ "path": "a.mp4", "times": ["0:30", 5] })).unwrap();
        assert_eq!(r.times, Some(vec![30.0, 5.0]));
        assert_eq!(r.path.as_deref(), Some("a.mp4"));
        let r = parse_frames(&json!({ "path": "a.mp4", "every_secs": "10" })).unwrap();
        assert_eq!(r.every_secs, Some(10.0));
        let r = parse_frames(&json!({ "timeline_times": ["1:00"], "project": "ep.mlt" })).unwrap();
        assert_eq!(r.timeline_times, Some(vec![60.0]));
        assert_eq!(r.project.as_deref(), Some("ep.mlt"));
        let both = parse_frames(&json!({ "path": "a.mp4", "times": ["1"], "every_secs": 2 }));
        assert_eq!(
            both.err().unwrap(),
            "Give path with times or every_secs, or timeline_times for the cut (and only one of those)."
        );
        let many: Vec<String> = (0..17).map(|i| i.to_string()).collect();
        let r = parse_frames(&json!({ "path": "a.mp4", "times": many }));
        assert_eq!(r.err().unwrap(), "At most 16 frames fit on a sheet.");
    }

    #[test]
    fn a_still_names_one_clip_and_one_moment() {
        let r = parse_still(&json!({ "path": "a.mp4" })).unwrap();
        assert_eq!((r.which.as_str(), r.at_secs), ("last", None));
        let r =
            parse_still(&json!({ "path": "a.mp4", "at": "0:04.5", "save_as": "s.png" })).unwrap();
        assert_eq!((r.which.as_str(), r.at_secs), ("time", Some(4.5)));
        assert_eq!(r.out.as_deref(), Some("s.png"));
        let hash = "a".repeat(64);
        let r = parse_still(
            &json!({ "video": format!("haruspex-video://localhost/{hash}"), "at": "first" }),
        )
        .unwrap();
        assert_eq!(r.video_hash.as_deref(), Some(hash.as_str()));
        assert_eq!(
            parse_still(&json!({})).err().unwrap(),
            "Give either path (a clip in the working folder) or video, not both."
        );
        assert_eq!(
            parse_still(&json!({ "video": "https://x/y.mp4" }))
                .err()
                .unwrap(),
            "video must be a haruspex-video:// URL from this conversation."
        );
        assert_eq!(
            parse_still(&json!({ "path": "a.mp4", "at": "middle" }))
                .err()
                .unwrap(),
            "at is \"first\", \"last\" or a time such as \"0:04.5\"."
        );
    }

    #[test]
    fn a_sheet_lists_each_frame_where_it_is() {
        let sheet = ContactSheet {
            data_url: "data:image/jpeg;base64,AA".into(),
            tiles: vec![
                video::Tile {
                    n: 1,
                    path: "a.mp4".into(),
                    source_secs: 30.0,
                    timeline_secs: None,
                    label: None,
                },
                video::Tile {
                    n: 2,
                    path: "b.mp4".into(),
                    source_secs: 2.0,
                    timeline_secs: Some(62.5),
                    label: None,
                },
            ],
        };
        let out = frames_answer(&sheet, "the cut");
        assert_eq!(
            out.content,
            "A sheet of 2 numbered frames follows, left to right, top to bottom:\n\
             1: a.mp4 at 0:30.0\n2: 1:02.5 in the cut, b.mp4 at 0:02.0"
        );
        assert_eq!(out.images, vec!["data:image/jpeg;base64,AA".to_string()]);
        assert_eq!(out.model_images[0].label, "frames of the cut");
    }

    #[test]
    fn every_schema_is_in_the_video_family() {
        let defs = definitions();
        let names: Vec<&str> = defs.iter().map(|(d, _)| d.function.name.as_str()).collect();
        assert_eq!(names, TOOLS);
        assert!(defs.iter().all(|(_, m)| m.family == "video"));
    }
}
