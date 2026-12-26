//! `video_speech_edits` and `voice_from_clip` with no window open, as the
//! window's `video-speech-edits.ts` and `voice-from-clip.ts` run them.
//! [`super::video_look::HeadlessVideo`] decides when they run here.

use haruspex_core::tools::{
    ToolDefinition, ToolExecContext, ToolMeta, ToolOutput, UserQuestionRequest,
};
use serde_json::{json, Value};

use super::video_args::{parse_time, text};
use super::video_look::refused;
use super::video_report::format_time;
use super::MediaHost;
use crate::video::edits::{self, Mapped, Placed, Plan, SpeechEdits};
use crate::video::format::ProjectSummary;
use crate::video::ops as video;
use crate::video::project::{ProjectOp, VideoSettings};

/// The tools this module runs.
pub const TOOLS: &[&str] = &["video_speech_edits", "voice_from_clip"];

/// The warning shown wherever a voice is saved (`VOICE_CONSENT_WARNING`).
pub const VOICE_CONSENT_WARNING: &str = "Only use your own voice, or a voice you have clear permission to use. Copying someone's voice without their consent is not allowed, can be illegal, and has led to lawsuits.";

/// The answer that saves a voice (`VOICE_CONSENT_YES`).
pub const VOICE_CONSENT_YES: &str = "This is my voice, or I have permission";

const CANCEL: &str = "Cancel";

/// What a call runs with.
pub struct Run<'a> {
    pub host: &'a MediaHost,
    pub workdir: &'a str,
    pub settings: VideoSettings,
    pub ctx: &'a ToolExecContext,
}

/// Run one of [`TOOLS`].
pub async fn execute(name: &str, args: &Value, run: Run<'_>) -> ToolOutput {
    let done = match name {
        "video_speech_edits" => speech_edits(args, &run).await,
        "voice_from_clip" => voice_from_clip(args, &run).await,
        _ => Err(format!("{name} is not run here.")),
    };
    match done {
        Ok(text) => ToolOutput::ok(text),
        Err(e) => refused(&e),
    }
}

fn join(dir: &str, rel: &str) -> String {
    if dir.is_empty() {
        rel.to_string()
    } else {
        format!("{dir}/{rel}")
    }
}

/// An edit list and where it sits.
struct Loaded {
    edits: SpeechEdits,
    episode: String,
    /// The clip, relative to the working folder.
    clip: String,
    summary: ProjectSummary,
    mapped: Vec<Mapped>,
}

fn load(path: &str, project: Option<&str>, workdir: &str) -> Result<Loaded, String> {
    let episode = edits::episode_of(path)
        .ok_or_else(|| format!("{path} is not an edit list (they are in .haruspex/edits/)."))?;
    let file = crate::fs_tools::resolve_in_workdir(std::path::Path::new(workdir), path)?;
    let text = std::fs::read_to_string(&file).map_err(|e| format!("Can't read {path}: {e}"))?;
    let list = SpeechEdits::parse(&text)
        .ok_or_else(|| format!("{path} is not an edit list the transcript viewer wrote."))?;
    let clip = join(&episode, list.clip());
    let found = video::video_transcript_for(workdir.into(), clip.clone())?;
    let current =
        found.is_some_and(|f| edits::transcript_hash(&f.transcript) == list.transcript_hash());
    if !current {
        return Err(format!(
            "The edits in {path} were made on an older transcript of {clip}, so their times may be wrong. Open the clip in the viewer, discard them and mark them again."
        ));
    }
    let summary = crate::video::project::summary(workdir, &episode, project)?;
    let mapped = edits::map_edits(&list, &clip, &summary.items);
    Ok(Loaded {
        edits: list,
        episode,
        clip,
        summary,
        mapped,
    })
}

fn save(path: &str, list: &SpeechEdits, workdir: &str) -> Result<(), String> {
    let file = crate::fs_tools::resolve_in_workdir(std::path::Path::new(workdir), path)?;
    std::fs::write(&file, list.to_text()).map_err(|e| format!("Can't write {path}: {e}"))
}

fn describe(m: &Mapped) -> String {
    let (id, what) = match m.edit() {
        edits::Edit::Cut { id, words, .. } => (id, format!("cut \"{words}\"")),
        edits::Edit::Replace {
            id,
            old,
            new,
            mode,
            voice,
            ..
        } => {
            let voice = voice
                .as_deref()
                .filter(|v| !v.is_empty())
                .map(|v| format!(", voice {v}"))
                .unwrap_or_default();
            (
                id,
                format!("replace \"{old}\" with \"{new}\" ({mode}{voice})"),
            )
        }
    };
    match m {
        Mapped::Problem { problem, .. } => format!("- {id}: {what} — can't: {problem}"),
        Mapped::Placed(p) => format!(
            "- {id}: {what} — clip {}, {}–{} in its own time, {}–{} in the video, {:.2} s",
            p.index,
            format_time(p.clip_from),
            format_time(p.clip_to),
            format_time(p.cut_from),
            format_time(p.cut_to),
            p.secs
        ),
    }
}

fn report(l: &Loaded, path: &str) -> String {
    let n = l.mapped.len();
    let head = format!(
        "{path}: {n} edit{} to do on {} ({}), {} done. Voice: {}.",
        if n == 1 { "" } else { "s" },
        l.summary.project,
        l.clip,
        l.edits.done().len(),
        l.edits.voice().unwrap_or("none chosen")
    );
    if n == 0 {
        return format!("{head}\nNothing left to do.");
    }
    let mut lines = vec![head];
    lines.extend(l.mapped.iter().map(describe));
    lines.push(
        "Apply them one at a time with apply: the id (a replace also needs take), and read the list again after each: positions move."
            .into(),
    );
    lines.join("\n")
}

async fn run_ops(
    ops: Vec<ProjectOp>,
    l: &Loaded,
    project: Option<&str>,
    run: &Run<'_>,
) -> Result<(), String> {
    for op in ops {
        video::video_project_op(
            run.workdir.into(),
            l.episode.clone(),
            project.map(String::from),
            op,
            run.settings.clone(),
        )
        .await?;
    }
    Ok(())
}

/// One edit made, said as the window says it; or why not, as `Ok` too:
/// only a cut or a replace made marks it done.
async fn apply_one(
    l: &Loaded,
    id: &str,
    take: Option<String>,
    project: Option<&str>,
    run: &Run<'_>,
) -> Result<(String, bool), String> {
    let Some(m) = l.mapped.iter().find(|x| x.edit().id() == id) else {
        return Ok((format!("There is no edit {id} left to do."), false));
    };
    let m: &Placed = match m {
        Mapped::Problem { problem, .. } => {
            return Ok((format!("Edit {id} can't be applied: {problem}"), false))
        }
        Mapped::Placed(p) => p,
    };
    let fps = l.summary.fps;
    let (old, new, mode) = match &m.edit {
        edits::Edit::Cut { words, .. } => {
            run_ops(vec![edits::cut_op(m, fps)], l, project, run).await?;
            return Ok((
                format!(
                    "Cut \"{words}\" ({} in the video).",
                    format_time(m.cut_from)
                ),
                true,
            ));
        }
        edits::Edit::Replace { old, new, mode, .. } => (old, new, mode),
    };
    let Some(take) = take else {
        return Ok((
            format!("Edit {id} is a replace: give take, the WAV of the new words."),
            false,
        ));
    };
    let overrides = run.settings.overrides.clone();
    let info = video::video_probe_file(
        run.workdir.into(),
        take.clone(),
        String::new(),
        String::new(),
        overrides.clone(),
    )
    .await?;
    let fitted = join(&l.episode, &format!("speech/{id}-fit.wav"));
    let steps = edits::replacement_steps(m, info.duration_secs, mode, &take, &fitted, fps);
    if let Some((factor, to)) = &steps.stretch {
        crate::tts::audio_stretch_file(
            run.workdir.into(),
            take.clone(),
            to.clone(),
            *factor,
            overrides,
        )
        .await?;
    }
    run_ops(steps.ops, l, project, run).await?;
    let how = match steps.plan {
        Plan::Fit { speed } => format!(
            "fitted to the {:.2} s gap (played at {speed:.2}×, pitch kept)",
            m.secs
        ),
        Plan::Trim { secs } => format!("{secs:.2} s of the gap cut out to match"),
        Plan::Hold { secs } => {
            format!("the picture held {secs:.2} s at the gap's end to make room")
        }
    };
    Ok((
        format!(
            "Replaced \"{old}\" with \"{new}\" at {}: the old words muted, the take {how}, on an audio track.",
            format_time(m.cut_from)
        ),
        true,
    ))
}

async fn speech_edits(args: &Value, run: &Run<'_>) -> Result<String, String> {
    let path = text(args, "path").ok_or("video_speech_edits needs \"path\", the edit list.")?;
    let project = text(args, "project");
    let mut l = load(&path, project.as_deref(), run.workdir)?;
    let mut lines = Vec::new();
    let voice = text(args, "set_voice");
    if let Some(v) = &voice {
        l.edits.set_voice(v);
        lines.push(format!("Voice set to {v}."));
    }
    let id = text(args, "apply");
    if let Some(id) = &id {
        let (said, made) = apply_one(&l, id, text(args, "take"), project.as_deref(), run).await?;
        lines.push(said);
        if made {
            l.edits.mark_done(std::slice::from_ref(id));
        }
    }
    let marks: Vec<String> = args
        .get("mark_done")
        .and_then(Value::as_array)
        .map(|m| {
            m.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    if !marks.is_empty() {
        l.edits.mark_done(&marks);
    }
    if voice.is_some() || id.is_some() || !marks.is_empty() {
        save(&path, &l.edits, run.workdir)?;
    }
    let fresh = if id.is_some() {
        load(&path, project.as_deref(), run.workdir)?
    } else {
        let mapped = edits::map_edits(&l.edits, &l.clip, &l.summary.items);
        Loaded { mapped, ..l }
    };
    lines.push(report(&fresh, &path));
    Ok(lines.join("\n"))
}

/// `voice_from_clip`'s arguments, or what is wrong with them (`parseClipArgs`).
pub fn parse_clip_args(args: &Value) -> Result<(String, f64, f64, String), String> {
    let path = text(args, "path");
    let name = text(args, "name");
    let from = args.get("from").and_then(parse_time);
    let to = args.get("to").and_then(parse_time);
    let (Some(path), Some(name), Some(from), Some(to)) = (path, name, from, to) else {
        return Err("voice_from_clip needs \"path\", \"from\", \"to\" and \"name\".".into());
    };
    let secs = to - from;
    if !(5.0..=30.0).contains(&secs) {
        return Err(format!(
            "The stretch is {secs:.1} s; pick 5–30 s (10–20 s is best) of one person speaking."
        ));
    }
    Ok((path, from, to, name))
}

async fn voice_from_clip(args: &Value, run: &Run<'_>) -> Result<String, String> {
    let (path, from, to, name) = parse_clip_args(args)?;
    let ctx = run.ctx;
    if !ctx.interaction.can_ask() {
        return Err("Saving a voice needs someone here to confirm it.".into());
    }
    // The question carries the warning, as on any route but the window's own.
    let question = format!(
        "Save the voice in {path}, {}–{}, as \"{name}\"? {VOICE_CONSENT_WARNING}",
        format_time(from),
        format_time(to)
    );
    let answer = ctx
        .interaction
        .ask_user(
            UserQuestionRequest {
                session_id: ctx.session_id.clone(),
                question,
                options: vec![VOICE_CONSENT_YES.into(), CANCEL.into()],
                multi_select: false,
                option_details: Vec::new(),
                image: None,
                body: None,
                ..Default::default()
            },
            ctx.cancel.clone(),
        )
        .await?;
    let yes = answer == VOICE_CONSENT_YES
        || answer
            .strip_prefix(VOICE_CONSENT_YES)
            .is_some_and(|rest| rest.starts_with("\n\n"));
    if !yes {
        return Ok(
            "Not saved: the user did not confirm it is their voice or one they may use.".into(),
        );
    }
    let voice = crate::voices::add_clip(
        &run.host.transcriber,
        &run.host.voices_root()?,
        run.workdir.into(),
        path,
        from,
        to,
        name,
        true,
        run.settings.overrides.clone(),
    )
    .await?;
    let says = if voice.ref_text.is_empty() {
        String::new()
    } else {
        format!(" It says: \"{}\"", voice.ref_text)
    };
    Ok(format!(
        "Saved the voice \"{}\" ({:.1} s).{says} generate_speech speaks in it with voice: \"{}\" when Settings → Audio → Speech engine is a llama.cpp server. Settings → Audio → Saved voices corrects what it says.",
        voice.name, voice.secs, voice.name
    ))
}

fn tool(name: &str, description: &str, parameters: Value) -> (ToolDefinition, ToolMeta) {
    (
        ToolDefinition::function(name, description, parameters),
        ToolMeta {
            name: name.into(),
            family: "video".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        },
    )
}

/// The window's schemas for the two tools.
pub fn definitions() -> Vec<(ToolDefinition, ToolMeta)> {
    vec![
        tool(
            "video_speech_edits",
            "Read a speech edit list the transcript viewer saved, and where each edit sits in the episode's project now. apply makes one edit in the project: a cut, or a replace with its take (muted under it, fitted or placed). Read it again after each apply.",
            json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "The edit list, relative to the working folder (…/.haruspex/edits/<clip>.edits.json)."
                    },
                    "project": { "type": "string", "description": "The project file. Omit for the episode's." },
                    "apply": { "type": "string", "description": "The id of one edit to make now." },
                    "take": {
                        "type": "string",
                        "description": "apply on a replace: the WAV of the new words, relative to the working folder."
                    },
                    "set_voice": {
                        "type": "string",
                        "description": "Store the saved voice replacements speak in."
                    },
                    "mark_done": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Ids to mark done without changing the project."
                    }
                },
                "required": ["path"]
            }),
        ),
        tool(
            "voice_from_clip",
            "Save a voice from a stretch of a recording in the working folder, for generate_speech to speak in. Pick 10–20 s of one person speaking with no music, from the word times of video_transcribe or transcribe_audio. The user is asked to confirm it is their voice or one they may use.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "The file, relative to the working folder." },
                    "from": { "type": "string", "description": "Where the speech starts, e.g. \"0:41.20\"." },
                    "to": { "type": "string", "description": "Where it ends." },
                    "name": { "type": "string", "description": "What to call the voice, e.g. \"Tim\"." }
                },
                "required": ["path", "from", "to", "name"]
            }),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_voice_needs_its_stretch_and_a_name() {
        assert_eq!(
            parse_clip_args(&json!({"path": "a.wav", "from": "0:41", "to": "0:55", "name": "Tim"})),
            Ok(("a.wav".into(), 41.0, 55.0, "Tim".into()))
        );
        assert!(
            parse_clip_args(&json!({"path": "a.wav", "from": 0, "to": 10}))
                .unwrap_err()
                .contains("\"name\"")
        );
        assert!(
            parse_clip_args(&json!({"path": "a.wav", "from": 0, "to": 3, "name": "T"}))
                .unwrap_err()
                .contains("The stretch is 3.0 s")
        );
    }

    #[test]
    fn a_list_is_refused_unless_it_was_made_on_the_kept_transcript() {
        let dir = tempfile::tempdir().unwrap();
        let wd = dir.path().to_string_lossy().into_owned();
        let edits = dir.path().join("ep/.haruspex/edits");
        std::fs::create_dir_all(&edits).unwrap();
        let list = json!({
            "version": 1, "clip": "raw/obs.mp4", "transcript_hash": "old",
            "edits": [], "done": []
        });
        std::fs::write(edits.join("obs.edits.json"), list.to_string()).unwrap();
        std::fs::write(edits.join("junk.edits.json"), "{}").unwrap();
        std::fs::create_dir_all(dir.path().join("ep/raw")).unwrap();
        std::fs::write(dir.path().join("ep/raw/obs.mp4"), b"").unwrap();
        let err = |path: &str| load(path, None, &wd).err().unwrap();
        assert!(
            err("ep/.haruspex/edits/obs.edits.json").contains("older transcript of ep/raw/obs.mp4")
        );
        assert!(err("ep/.haruspex/edits/junk.edits.json")
            .contains("is not an edit list the transcript viewer wrote"));
        assert!(err("ep/a.json").contains("they are in .haruspex/edits/"));
    }

    #[test]
    fn the_schemas_are_the_window_s() {
        let names: Vec<_> = definitions().into_iter().map(|(_, m)| m.name).collect();
        assert_eq!(names, TOOLS);
    }
}
