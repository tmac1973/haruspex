//! The last four stages of a run: Sound, Assemble, Render and Report, with
//! the music and speech hosts, the video tools and the episode's files
//! behind the pure parts in `sound.rs`, `assemble.rs`, `render.rs` and
//! `report.rs`.
//!
//! Ports `src/lib/agent/jobs/types/video-sequence/finishStages.ts`. Music on
//! an ace-server is the window's alone (`MusicPlace::NeedsWindow`), so a
//! spec with music fails the Sound stage there instead of leaving it out.

use std::collections::BTreeMap;

use async_trait::async_trait;
use serde::Deserialize;

use super::assemble::{
    build_cut, place_sound, speech_placed, timeline, ClipOnDisk, CutFormat, CutInput, ExistingClip,
    Format,
};
use super::config::{SequenceEditor, VideoSequenceConfig};
use super::files::{read_progress, write_progress};
use super::io::RunIo;
use super::plan::ClipPlan;
use super::progress::{merge_progress, progress_keys, FileProgress, SequenceProgress, StepStatus};
use super::render::{render_and_wait, IoRender};
use super::report::{render_sequence_report, MadeFile, RenderResult, ReportInput};
use super::sound::{make_sound, SoundDeps, SoundMade, SoundRun};
use super::spec::{project_format, SequenceSpec, REPORT_FILE};
use super::stage_error::StageError;
use super::stages::{ASSEMBLE, RENDER, REPORT, SOUND};
use super::step_marks::StepMarks;
use crate::db::Database;
use crate::job_media::{MusicPlace, SongRequest, Sound};
use crate::settings::{get_section_value, section_for_app_key};

/// Said when the spec has music and Settings → Music generation is an
/// ace-server, which only the window reaches.
pub const MUSIC_NEEDS_WINDOW: &str = "The spec has music, and the ace-server in Settings → \
     Music generation works only from the Haruspex window. Choose a llama-toolchest server \
     there, or take the music out of the spec.";

/// Settings → Video editing as the stages need it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoPrefs {
    /// The project format (`videoPreset`).
    pub preset: String,
    /// The render's encoder (`videoEncoder`).
    pub encoder: String,
}

/// Settings → Video editing's format and encoder, or their defaults.
pub fn video_prefs(db: &Database) -> VideoPrefs {
    let text = |key: &str, default: &str| {
        get_section_value(db, section_for_app_key(key))
            .ok()
            .flatten()
            .and_then(|s| s.get(key)?.as_str().map(str::trim).map(str::to_string))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| default.to_string())
    };
    VideoPrefs {
        preset: text("videoPreset", "1080p60"),
        encoder: text("videoEncoder", "libx264"),
    }
}

/// What the four stages work from (`FinishRun`).
pub struct FinishRun<'a> {
    pub spec: &'a SequenceSpec,
    pub plan: &'a ClipPlan,
    /// Each clip in the episode folder, by its path there, as the run's
    /// context probed them (`episodeClips`).
    pub existing: &'a BTreeMap<String, ExistingClip>,
    /// Notes from validation, for the report.
    pub notes: &'a [String],
    pub started_ms: i64,
    /// The run's id: its render is owned by `job:<run id>`.
    pub run_id: i64,
    pub prefs: &'a VideoPrefs,
}

/// [`SoundDeps`] over the sound host and the app's commands (`soundDeps`).
/// `progress` is the rest of the progress file, written with the beds and
/// lines as they are when one is made.
struct IoSound<'a> {
    io: &'a RunIo,
    marks: &'a dyn StepMarks,
    can_extend: bool,
    progress: &'a SequenceProgress,
}

#[async_trait]
impl SoundDeps for IoSound<'_> {
    fn can_extend(&self) -> bool {
        self.can_extend
    }

    async fn song(&self, request: &SongRequest) -> Result<Sound, String> {
        let host = self.io.sound_host()?;
        host.song(request, &self.io.cancel).await
    }

    async fn speak(&self, text: &str, voice: Option<&str>) -> Result<Sound, String> {
        let host = self.io.sound_host()?;
        host.speak(text, voice, &self.io.cancel).await
    }

    async fn save(&self, hash: &str, rel: &str) -> Result<(), String> {
        self.io.save_cached(hash, rel).await
    }

    async fn join(&self, parts: &[String], crossfade_secs: u32, out: &str) -> Result<(), String> {
        self.io
            .crossfade_join(parts, f64::from(crossfade_secs), out)
            .await
    }

    async fn exists(&self, rel: &str) -> bool {
        self.io.files.exists(rel).await
    }

    async fn save_progress(
        &self,
        music: &BTreeMap<String, FileProgress>,
        narration: &BTreeMap<String, FileProgress>,
    ) -> Result<(), String> {
        let mut now = self.progress.clone();
        now.music = music.clone();
        now.narration = narration.clone();
        write_progress(&self.io.files, &now).await
    }

    fn status(&self, text: &str) {
        self.marks.status(SOUND, text);
    }

    fn seed(&self) -> u64 {
        random_seed()
    }
}

/// A seed for a song that pinned none: a non-negative 32-bit integer
/// (`randomSeed`).
fn random_seed() -> u64 {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut buf = [0u8; 4];
    if SystemRandom::new().fill(&mut buf).is_err() {
        return crate::time_util::now_ms_u64() & 0x7fff_ffff;
    }
    u64::from(u32::from_le_bytes(buf) & 0x7fff_ffff)
}

/// What the four stages share as they go (`Shared`).
struct Shared<'a> {
    marks: &'a dyn StepMarks,
    io: &'a RunIo,
    cfg: &'a VideoSequenceConfig,
    run: &'a FinishRun<'a>,
    progress: SequenceProgress,
}

impl Shared<'_> {
    async fn save(&self) -> Result<(), StageError> {
        write_progress(&self.io.files, &self.progress)
            .await
            .map_err(|e| self.io.failed(e))
    }
}

/// Whether the music host can lengthen a song; why there are no beds when
/// it can't make them here.
async fn can_extend(io: &RunIo) -> Result<bool, StageError> {
    let host = io.sound_host()?;
    if host.music() == MusicPlace::NeedsWindow {
        return Err(StageError::Failed(MUSIC_NEEDS_WINDOW.into()));
    }
    let tasks = host
        .music_tasks(&io.cancel)
        .await
        .map_err(|e| io.failed(e))?;
    Ok(tasks.iter().any(|t| t == "repaint"))
}

async fn sound_stage(sh: &mut Shared<'_>) -> Result<SoundMade, StageError> {
    let (marks, io, spec, plan) = (sh.marks, sh.io, sh.run.spec, sh.run.plan);
    marks.start(SOUND);
    marks.abort_if_cancelled()?;
    let mut sound = SoundMade::default();
    if !spec.sound.music.is_empty() || !spec.sound.narration.is_empty() {
        let can_extend = if spec.sound.music.is_empty() {
            false
        } else {
            can_extend(io).await?
        };
        let sections = timeline(spec, plan, sh.run.existing).sections;
        let keys = progress_keys(spec, plan);
        let mut run = SoundRun {
            spec,
            sections: &sections,
            keys: &keys,
            music: sh.progress.music.clone(),
            narration: sh.progress.narration.clone(),
        };
        let deps = IoSound {
            io,
            marks,
            can_extend,
            progress: &sh.progress,
        };
        sound = make_sound(&mut run, &deps)
            .await
            .map_err(|e| io.failed(e))?;
        sh.progress.music = run.music;
        sh.progress.narration = run.narration;
    }
    let made: Vec<String> = sound
        .beds
        .iter()
        .map(|b| format!("- music {}: {}", b.id, b.file))
        .chain(
            sound
                .lines
                .iter()
                .map(|l| format!("- narration: {}", l.file)),
        )
        .collect();
    let output = if made.is_empty() {
        "No music or narration in the spec.".to_string()
    } else {
        made.join("\n")
    };
    marks.succeed(SOUND, &output);
    Ok(sound)
}

/// What `video_project_cut` answers (the app's `CutResult`), cut to what
/// the stage reads.
#[derive(Deserialize)]
struct CutMade {
    summary: CutSummary,
    #[serde(default)]
    notes: Vec<String>,
    #[serde(default)]
    created: bool,
}

#[derive(Deserialize)]
struct CutSummary {
    project: String,
}

/// The project, and the notes the cut made.
async fn assemble_stage(
    sh: &mut Shared<'_>,
    sound: &SoundMade,
) -> Result<(String, Vec<String>), StageError> {
    let (marks, io, spec, plan) = (sh.marks, sh.io, sh.run.spec, sh.run.plan);
    marks.start(ASSEMBLE);
    marks.abort_if_cancelled()?;
    let format = project_format(
        (plan.width, plan.height, plan.fps),
        spec.preset.as_deref(),
        &sh.run.prefs.preset,
    );
    let clips: BTreeMap<String, ClipOnDisk> = sh
        .progress
        .clips
        .iter()
        .filter(|(_, c)| c.status == StepStatus::Done)
        .filter_map(|(id, c)| {
            let clip = ClipOnDisk {
                file: c.file.clone()?,
                has_audio: c.has_audio.unwrap_or(false),
                continued: c.continued.unwrap_or(false),
            };
            Some((id.clone(), clip))
        })
        .collect();
    let path = |rel: &str| io.files.path(rel);
    let mut placed = place_sound(spec, sound);
    placed.extend(speech_placed(spec, plan, sh.run.existing));
    let (cut, notes) = build_cut(&CutInput {
        spec,
        plan,
        clips: &clips,
        existing: sh.run.existing,
        path: &path,
        format: CutFormat {
            preset: format.preset.clone(),
            width: format.width,
            height: format.height,
        },
        editor: sh.cfg.editor.map(|e| match e {
            SequenceEditor::Shotcut => Format::Shotcut,
            SequenceEditor::Kdenlive => Format::Kdenlive,
        }),
        sound: placed,
    })?;
    let spec_json = serde_json::to_value(&cut).map_err(|e| StageError::Failed(e.to_string()))?;
    let answer = io.project_cut(&spec_json).await.map_err(|e| io.failed(e))?;
    let made: CutMade = serde_json::from_value(answer)
        .map_err(|e| StageError::Failed(format!("video_project_cut: {e}")))?;
    let project = made.summary.project;
    sh.progress.project = Some(project.clone());
    sh.save().await?;
    let mut all = notes;
    all.extend(made.notes);
    let what = format!(
        "{} {project}: {} clips, {}.",
        if made.created { "Made" } else { "Updated" },
        cut.items.len(),
        format.preset
    );
    let output: Vec<&str> = std::iter::once(what.as_str())
        .chain(all.iter().map(String::as_str))
        .collect();
    marks.succeed(ASSEMBLE, &output.join("\n"));
    Ok((project, all))
}

async fn render_stage(sh: &mut Shared<'_>, project: &str) -> Result<RenderResult, StageError> {
    let (marks, io) = (sh.marks, sh.io);
    marks.start(RENDER);
    marks.abort_if_cancelled()?;
    let deps = IoRender {
        io,
        marks,
        project,
        encoder: &sh.run.prefs.encoder,
    };
    let render = render_and_wait(&format!("job:{}", sh.run.run_id), &deps).await?;
    sh.progress.render = Some(render.path.clone());
    sh.save().await?;
    let problems = render.check.as_ref().map_or(&[][..], |c| &c.problems[..]);
    let output: Vec<String> = std::iter::once(format!("Rendered {}.", render.path))
        .chain(problems.iter().map(|p| format!("- {p}")))
        .collect();
    marks.succeed(RENDER, &output.join("\n"));
    Ok(render)
}

/// Sound, Assemble, Render and Report (`finishStages`); the render.
pub async fn finish_stages(
    marks: &dyn StepMarks,
    io: &RunIo,
    cfg: &VideoSequenceConfig,
    run: &FinishRun<'_>,
) -> Result<RenderResult, StageError> {
    let progress = merge_progress(read_progress(&io.files).await, run.spec, run.plan);
    let mut sh = Shared {
        marks,
        io,
        cfg,
        run,
        progress,
    };
    let sound = sound_stage(&mut sh).await?;
    let (project, notes) = assemble_stage(&mut sh, &sound).await?;
    let render = render_stage(&mut sh, &project).await?;
    marks.start(REPORT);
    let music: Vec<MadeFile> = sound
        .beds
        .iter()
        .map(|b| MadeFile {
            id: b.id.clone(),
            file: b.file.clone(),
        })
        .collect();
    let narration: Vec<MadeFile> = sound
        .lines
        .iter()
        .map(|l| MadeFile {
            id: l.id.clone(),
            file: l.file.clone(),
        })
        .collect();
    let all_notes: Vec<String> = run.notes.iter().cloned().chain(notes).collect();
    let report = render_sequence_report(&ReportInput {
        spec: run.spec,
        plan: run.plan,
        clips: &sh.progress.clips,
        project: Some(&project),
        render: Some(&render),
        music: &music,
        narration: &narration,
        notes: &all_notes,
        started_ms: run.started_ms,
        finished_ms: crate::time_util::now_ms(),
    });
    io.files
        .write_text(REPORT_FILE, &report)
        .await
        .map_err(|e| io.failed(e))?;
    marks.succeed(
        REPORT,
        &format!("Wrote {}.\n\n{report}", io.files.path(REPORT_FILE)),
    );
    Ok(render)
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use serde_json::{json, Value};

    use super::super::config::config_defaults;
    use super::super::io::fake::{run_io_in, FakeSound};
    use super::super::io::NO_SOUND;
    use super::super::plan::{plan_clips, PlanItem};
    use super::super::progress::{item_keys, ClipProgress};
    use super::super::render::fake::task;
    use super::super::spec::{ExistingSection, Join, JoinKind, Narration, Section, PROGRESS_FILE};
    use super::super::step_marks::fake::FakeSteps;
    use super::super::test_specs::{fox_spec, ltx_model};
    use super::*;
    use crate::db::types::{BackgroundTask, TaskState};
    use crate::inference::CancellationToken;
    use crate::job_media::JobMediaHost;
    use crate::sync_util::LockExt;

    /// The app's media commands over a temporary working folder: a saved or
    /// joined sound is a file there, the cut answers `cut_result`, and the
    /// render task is `renders` in turn.
    struct Media {
        dir: PathBuf,
        cuts: Mutex<Vec<Value>>,
        joins: Mutex<Vec<(Vec<String>, String)>>,
        cancelled: Mutex<Vec<String>>,
        cut_result: Mutex<Value>,
        /// As `video_render_start` starts it, then as `task_list` gives it.
        renders: Mutex<VecDeque<BackgroundTask>>,
        /// Stopped on the first `task_list`.
        stop: Mutex<Option<CancellationToken>>,
    }

    impl Media {
        fn new(dir: &Path) -> Self {
            Self {
                dir: dir.to_path_buf(),
                cuts: Mutex::default(),
                joins: Mutex::default(),
                cancelled: Mutex::default(),
                cut_result: Mutex::new(json!({ "created": true, "notes": [] })),
                renders: Mutex::new(VecDeque::from([task(
                    TaskState::Done,
                    Some(100.0),
                    Some(rendered_json(None)),
                    None,
                )])),
                stop: Mutex::default(),
            }
        }

        fn touch(&self, rel: &Value) {
            let path = self.dir.join(rel.as_str().unwrap());
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, [1]).unwrap();
        }

        fn renders(&self, list: Vec<BackgroundTask>) {
            *self.renders.lock_or_recover() = list.into();
        }
    }

    #[async_trait]
    impl JobMediaHost for Media {
        async fn command(
            &self,
            name: &str,
            args: Value,
            cancel: &CancellationToken,
        ) -> Result<Value, String> {
            // As the app's host: a stopped run's call is dropped.
            if cancel.is_cancelled() {
                return Err("Cancelled.".into());
            }
            Ok(match name {
                "audio_save_in_folder" => {
                    self.touch(&args["relPath"]);
                    Value::Null
                }
                "audio_crossfade_join" => {
                    let parts = serde_json::from_value(args["parts"].clone()).unwrap();
                    let out = args["out"].as_str().unwrap().to_string();
                    self.joins.lock_or_recover().push((parts, out));
                    self.touch(&args["out"]);
                    Value::Null
                }
                "video_project_cut" => {
                    self.cuts.lock_or_recover().push(args["spec"].clone());
                    let mut answer = self.cut_result.lock_or_recover().clone();
                    answer["summary"] = json!({ "project": "ep1/ep1.mlt" });
                    answer
                }
                "video_render_start" => {
                    let first = self.renders.lock_or_recover().pop_front().unwrap();
                    serde_json::to_value(first).unwrap()
                }
                "task_list" => {
                    if let Some(stop) = self.stop.lock_or_recover().take() {
                        stop.cancel();
                    }
                    let mut renders = self.renders.lock_or_recover();
                    let now = if renders.len() > 1 {
                        renders.pop_front()
                    } else {
                        renders.front().cloned()
                    };
                    json!(now.into_iter().collect::<Vec<_>>())
                }
                "task_cancel" => {
                    let id = args["id"].as_str().unwrap().to_string();
                    self.cancelled.lock_or_recover().push(id);
                    Value::Null
                }
                "task_take_notices" => json!([]),
                _ => Value::Null,
            })
        }
    }

    fn rendered_json(check: Option<Value>) -> Value {
        json!({
            "path": "ep1/renders/ep1.mp4",
            "absPath": "/videos/ep1/renders/ep1.mp4",
            "check": check
        })
    }

    fn rendered() -> RenderResult {
        serde_json::from_value(rendered_json(None)).unwrap()
    }

    /// Snow then forest, cut together, with a piano bed under both and one
    /// narration line.
    fn spec(seconds: f64) -> SequenceSpec {
        let mut s = fox_spec();
        s.style = "documentary look".into();
        for section in &mut s.sections {
            if let Section::Generated(g) = section {
                g.seconds = seconds;
            }
        }
        s.joins = vec![Join {
            kind: JoinKind::Cut,
            secs: None,
            prompt: None,
        }];
        s.sound.music[0].caption = "solo piano".into();
        s.sound.narration = vec![Narration {
            section: "forest".into(),
            at_secs: 2.0,
            text: "Foxes hunt by sound.".into(),
            voice: None,
        }];
        s.reanchor_every = 0;
        s
    }

    fn silent(mut s: SequenceSpec) -> SequenceSpec {
        s.sound.music.clear();
        s.sound.narration.clear();
        s
    }

    struct Harness {
        dir: Arc<tempfile::TempDir>,
        media: Arc<Media>,
        sound: Arc<FakeSound>,
        io: RunIo,
        steps: FakeSteps,
        cfg: VideoSequenceConfig,
        existing: BTreeMap<String, ExistingClip>,
    }

    fn harness(sound: FakeSound) -> Harness {
        let dir = Arc::new(tempfile::tempdir().unwrap());
        let media = Arc::new(Media::new(dir.path()));
        let sound = Arc::new(sound);
        let io = run_io_in(dir.path(), media.clone(), Some(sound.clone()));
        let mut cfg = config_defaults();
        cfg.episode_dir = "ep1".into();
        Harness {
            dir,
            media,
            sound,
            io,
            steps: FakeSteps::default(),
            cfg,
            existing: BTreeMap::new(),
        }
    }

    fn plan_of(s: &SequenceSpec) -> ClipPlan {
        plan_clips(s, &ltx_model(), false, None)
    }

    /// The progress the Generate stage leaves: every clip done but `skip`.
    async fn generated(h: &Harness, s: &SequenceSpec, plan: &ClipPlan, skip: &[&str]) {
        let mut p = merge_progress(None, s, plan);
        let keys = item_keys(s, plan);
        for item in &plan.items {
            let PlanItem::Generate(g) = item else {
                continue;
            };
            if skip.contains(&g.id.as_str()) {
                continue;
            }
            let mut clip = ClipProgress::new(keys[&g.id].clone(), StepStatus::Done);
            clip.file = Some(format!("generated/{}.webm", g.id));
            clip.seed = Some(1);
            clip.has_audio = Some(false);
            p.clips.insert(g.id.clone(), clip);
        }
        write_progress(&h.io.files, &p).await.unwrap();
    }

    async fn finish(h: &Harness, s: &SequenceSpec) -> Result<RenderResult, StageError> {
        let plan = plan_of(s);
        let notes = vec!["A validation note.".to_string()];
        let prefs = VideoPrefs {
            preset: "1080p60".into(),
            encoder: "libx264".into(),
        };
        let run = FinishRun {
            spec: s,
            plan: &plan,
            existing: &h.existing,
            notes: &notes,
            started_ms: crate::time_util::now_ms(),
            run_id: 9,
            prefs: &prefs,
        };
        finish_stages(&h.steps, &h.io, &h.cfg, &run).await
    }

    /// [`finish`] after the Generate stage made every clip.
    async fn finish_made(h: &Harness, s: &SequenceSpec) -> Result<RenderResult, StageError> {
        generated(h, s, &plan_of(s), &[]).await;
        finish(h, s).await
    }

    fn progress(h: &Harness) -> Value {
        let path = h.dir.path().join("ep1").join(PROGRESS_FILE);
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn report(h: &Harness) -> Option<String> {
        std::fs::read_to_string(h.dir.path().join("ep1/REPORT-sequence.md")).ok()
    }

    fn has(h: &Harness, rel: &str) -> bool {
        h.dir.path().join(rel).exists()
    }

    fn cut(h: &Harness) -> Value {
        h.media.cuts.lock_or_recover()[0].clone()
    }

    #[tokio::test]
    async fn makes_the_sound_assembles_the_project_renders_it_and_writes_the_report() {
        let h = harness(FakeSound::default());
        let s = spec(10.0);
        let plan = plan_of(&s);
        assert_eq!(finish_made(&h, &s).await, Ok(rendered()));

        // Sound: one song under both sections, and the line spoken.
        let songs = h.sound.songs.lock_or_recover().clone();
        assert_eq!(songs.len(), 1);
        assert_eq!(songs[0].title, "piano");
        // As long as the two sections' clips: their frame counts round 20 s up.
        assert!((20.0..=21.0).contains(&songs[0].duration_sec));
        assert_eq!(
            *h.sound.said.lock_or_recover(),
            [("Foxes hunt by sound.".to_string(), None)]
        );
        assert!(has(&h, "ep1/music/piano.mp3"));
        assert!(has(&h, "ep1/narration/forest-1.wav"));
        assert_eq!(
            h.steps.step(SOUND).output,
            "- music piano: music/piano.mp3\n- narration: narration/forest-1.wav"
        );

        // Assemble: every clip on the main track, the sound under it.
        let cut = cut(&h);
        let paths: Vec<&str> = cut["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["path"].as_str().unwrap())
            .collect();
        let want: Vec<String> = plan
            .items
            .iter()
            .map(|i| format!("ep1/generated/{}.webm", i.id()))
            .collect();
        assert_eq!(paths, want);
        assert_eq!(cut["editor"], Value::Null);
        let audio = cut["audio"].as_array().unwrap();
        assert_eq!(audio[0]["path"], "ep1/music/piano.mp3");
        assert_eq!(audio[0]["atSecs"], json!(0.0));
        assert_eq!(audio[0]["lufs"], json!(-30.0));
        assert_eq!(audio[1]["path"], "ep1/narration/forest-1.wav");
        assert_eq!(audio[1]["lufs"], json!(-14.0));
        assert!((audio[1]["atSecs"].as_f64().unwrap() - 12.0).abs() < 0.5);
        assert_eq!(
            h.steps.step(ASSEMBLE).output,
            format!(
                "Made ep1/ep1.mlt: {} clips, {}.\n\
                 The clips have no sound of their own: the video model made them silent.",
                plan.items.len(),
                cut["preset"].as_str().unwrap()
            )
        );

        // Render and Report.
        assert_eq!(h.steps.step(RENDER).output, "Rendered ep1/renders/ep1.mp4.");
        let report = report(&h).unwrap();
        assert!(report.starts_with("# Fox seasons"));
        assert!(report.contains("The project is ep1/ep1.mlt."));
        assert!(report.contains("music piano (music/piano.mp3)"));
        assert!(report.contains("- A validation note."));
        assert!(report.contains("- The clips have no sound of their own"));
        assert_eq!(
            h.steps.step(REPORT).output,
            format!("Wrote ep1/REPORT-sequence.md.\n\n{report}")
        );
        for step in [SOUND, ASSEMBLE, RENDER, REPORT] {
            assert_eq!(h.steps.step(step).status, "succeeded");
        }
        let p = progress(&h);
        assert_eq!(p["project"], "ep1/ep1.mlt");
        assert_eq!(p["render"], "ep1/renders/ep1.mp4");
        assert_eq!(p["music"]["piano"]["status"], "done");
        assert_eq!(p["music"]["piano"]["file"], "music/piano.mp3");
        assert_eq!(p["narration"]["forest-1"]["file"], "narration/forest-1.wav");
        assert!(h.media.cancelled.lock_or_recover().is_empty());
    }

    #[tokio::test]
    async fn makes_no_sound_for_a_spec_without_music_or_narration_and_asks_no_host() {
        let mut h = harness(FakeSound::default());
        h.io.sound = None;
        finish_made(&h, &silent(spec(10.0))).await.unwrap();
        assert_eq!(
            h.steps.step(SOUND).output,
            "No music or narration in the spec."
        );
        assert_eq!(cut(&h)["audio"], Value::Null);
        assert_eq!(h.steps.step(REPORT).status, "succeeded");
    }

    #[tokio::test]
    async fn keeps_the_sound_a_run_already_made_and_updates_the_project() {
        let h = harness(FakeSound::default());
        let s = spec(10.0);
        finish_made(&h, &s).await.unwrap();
        *h.media.cut_result.lock_or_recover() =
            json!({ "created": false, "notes": ["Kept your edits."] });
        h.media.renders(vec![task(
            TaskState::Done,
            None,
            Some(rendered_json(None)),
            None,
        )]);
        let again = Harness {
            steps: FakeSteps::default(),
            dir: h.dir.clone(),
            media: h.media.clone(),
            sound: h.sound.clone(),
            io: h.io.clone(),
            cfg: h.cfg.clone(),
            existing: BTreeMap::new(),
        };
        finish(&again, &s).await.unwrap();
        assert_eq!(again.sound.songs.lock_or_recover().len(), 1);
        assert_eq!(again.sound.said.lock_or_recover().len(), 1);
        assert!(again
            .steps
            .step(SOUND)
            .output
            .contains("- music piano: music/piano.mp3"));
        let assembled = again.steps.step(ASSEMBLE).output;
        assert!(
            assembled.starts_with("Updated ep1/ep1.mlt: "),
            "{assembled}"
        );
        assert!(assembled.contains("\nKept your edits."));
        assert!(report(&again).unwrap().contains("- Kept your edits."));
    }

    #[tokio::test]
    async fn extends_a_long_bed_where_the_music_model_can_repaint() {
        let h = harness(FakeSound::default());
        let mut s = spec(150.0);
        s.sound.narration.clear();
        finish_made(&h, &s).await.unwrap();
        let repaints: Vec<bool> = h
            .sound
            .songs
            .lock_or_recover()
            .iter()
            .map(|q| q.repaint.is_some())
            .collect();
        assert_eq!(repaints, [false, true]);
        assert!(h.media.joins.lock_or_recover().is_empty());
        assert_eq!(h.steps.step(SOUND).output, "- music piano: music/piano.mp3");
    }

    #[tokio::test]
    async fn joins_several_songs_for_a_long_bed_where_it_can_t() {
        let h = harness(FakeSound {
            tasks: vec!["text2music".into()],
            ..FakeSound::default()
        });
        let mut s = spec(150.0);
        s.sound.narration.clear();
        finish_made(&h, &s).await.unwrap();
        let titles: Vec<String> = h
            .sound
            .songs
            .lock_or_recover()
            .iter()
            .map(|q| q.title.clone())
            .collect();
        assert_eq!(titles, ["piano 1", "piano 2"]);
        assert_eq!(
            *h.media.joins.lock_or_recover(),
            [(
                vec![
                    "ep1/music/piano-1.mp3".to_string(),
                    "ep1/music/piano-2.mp3".to_string()
                ],
                "ep1/music/piano.wav".to_string()
            )]
        );
        assert_eq!(h.steps.step(SOUND).output, "- music piano: music/piano.wav");
    }

    #[tokio::test]
    async fn fails_at_sound_when_the_music_is_on_an_ace_server() {
        let h = harness(FakeSound {
            place: MusicPlace::NeedsWindow,
            ..FakeSound::default()
        });
        assert_eq!(
            finish_made(&h, &spec(10.0)).await,
            Err(StageError::Failed(MUSIC_NEEDS_WINDOW.into()))
        );
        assert!(h.sound.songs.lock_or_recover().is_empty());
        assert!(h.media.cuts.lock_or_recover().is_empty());
        assert_eq!(h.steps.step(SOUND).status, "running");
    }

    #[tokio::test]
    async fn fails_at_sound_with_no_sound_host_when_the_spec_has_sound() {
        let mut h = harness(FakeSound::default());
        h.io.sound = None;
        assert_eq!(
            finish_made(&h, &spec(10.0)).await,
            Err(StageError::Failed(NO_SOUND.into()))
        );
    }

    #[tokio::test]
    async fn opens_the_project_in_the_job_s_editor() {
        let mut h = harness(FakeSound::default());
        h.cfg.editor = Some(SequenceEditor::Kdenlive);
        finish_made(&h, &silent(spec(10.0))).await.unwrap();
        assert_eq!(cut(&h)["editor"], "kdenlive");
    }

    #[tokio::test]
    async fn places_an_existing_clip_from_the_episode_folder() {
        let mut h = harness(FakeSound::default());
        let mut s = silent(spec(10.0));
        s.sections.insert(
            0,
            Section::Existing(ExistingSection {
                id: "intro".into(),
                path: "intro.mp4".into(),
                in_secs: None,
                out_secs: None,
                fit: None,
            }),
        );
        s.joins.insert(
            0,
            Join {
                kind: JoinKind::Cut,
                secs: None,
                prompt: None,
            },
        );
        h.existing.insert(
            "intro.mp4".into(),
            ExistingClip {
                secs: 4.0,
                width: Some(1920),
                height: Some(1080),
            },
        );
        finish_made(&h, &s).await.unwrap();
        assert_eq!(cut(&h)["items"][0]["path"], "ep1/intro.mp4");
    }

    #[tokio::test]
    async fn fails_at_assemble_on_a_clip_that_was_not_made_before_making_a_project() {
        let h = harness(FakeSound::default());
        let s = silent(spec(10.0));
        generated(&h, &s, &plan_of(&s), &["forest-01"]).await;
        assert_eq!(
            finish(&h, &s).await,
            Err(StageError::Failed(
                "Clip forest-01 was not made; run the job again to make it.".into()
            ))
        );
        assert!(h.media.cuts.lock_or_recover().is_empty());
        assert_eq!(h.steps.step(SOUND).status, "succeeded");
        assert_eq!(h.steps.step(ASSEMBLE).status, "running");
        assert_eq!(report(&h), None);
    }

    #[tokio::test]
    async fn leaves_out_a_clip_that_failed_so_assemble_asks_for_it_to_be_made() {
        let h = harness(FakeSound::default());
        let s = silent(spec(10.0));
        generated(&h, &s, &plan_of(&s), &[]).await;
        let mut p = read_progress(&h.io.files).await.unwrap();
        p.clips.get_mut("snow-01").unwrap().status = StepStatus::Failed;
        write_progress(&h.io.files, &p).await.unwrap();
        let got = finish(&h, &s).await.unwrap_err().to_string();
        assert!(got.starts_with("Clip snow-01 was not made"), "{got}");
    }

    #[tokio::test]
    async fn fails_at_sound_when_a_song_can_t_be_made() {
        let h = harness(FakeSound {
            fail: Some("the music server is down".into()),
            ..FakeSound::default()
        });
        assert_eq!(
            finish_made(&h, &spec(10.0)).await,
            Err(StageError::Failed("the music server is down".into()))
        );
        assert!(h.media.cuts.lock_or_recover().is_empty());
        assert_eq!(h.steps.step(SOUND).status, "running");
    }

    #[tokio::test]
    async fn lists_the_render_check_s_problems() {
        let h = harness(FakeSound::default());
        let check = json!({
            "durationSecs": 20, "expectedSecs": 20, "sizeBytes": 1, "width": 1280,
            "height": 704, "fps": 24, "hasAudio": true, "loudness": null,
            "problems": ["The sound is very quiet."]
        });
        h.media.renders(vec![task(
            TaskState::Done,
            None,
            Some(rendered_json(Some(check))),
            None,
        )]);
        finish_made(&h, &silent(spec(10.0))).await.unwrap();
        assert_eq!(
            h.steps.step(RENDER).output,
            "Rendered ep1/renders/ep1.mp4.\n- The sound is very quiet."
        );
        assert!(report(&h).unwrap().contains("- The sound is very quiet."));
    }

    #[tokio::test(start_paused = true)]
    async fn waits_for_the_render_saying_how_far_it_is() {
        let h = harness(FakeSound::default());
        h.media.renders(vec![
            task(TaskState::Running, Some(0.0), None, None),
            task(TaskState::Running, Some(49.6), None, None),
            task(
                TaskState::Done,
                Some(100.0),
                Some(rendered_json(None)),
                None,
            ),
        ]);
        assert_eq!(finish_made(&h, &silent(spec(10.0))).await, Ok(rendered()));
        let said = h.steps.said.lock_or_recover().clone();
        assert_eq!(said, ["Rendering: 50%", "Rendering: 100%"]);
        assert_eq!(h.steps.step(RENDER).output, "Rendered ep1/renders/ep1.mp4.");
    }

    #[tokio::test]
    async fn fails_with_the_render_s_reason_keeping_the_project_in_the_progress() {
        let h = harness(FakeSound::default());
        h.media.renders(vec![task(
            TaskState::Failed,
            None,
            None,
            Some("melt crashed"),
        )]);
        assert_eq!(
            finish_made(&h, &silent(spec(10.0))).await,
            Err(StageError::Failed(
                "The render failed: melt crashed.".into()
            ))
        );
        let p = progress(&h);
        assert_eq!(p["project"], "ep1/ep1.mlt");
        assert_eq!(p.get("render"), None);
        assert_eq!(h.steps.step(RENDER).status, "running");
        assert_eq!(report(&h), None);
    }

    #[tokio::test]
    async fn stops_before_any_sound_when_the_run_is_already_stopped() {
        let h = harness(FakeSound::default());
        h.steps.stop();
        assert_eq!(
            finish_made(&h, &spec(10.0)).await,
            Err(StageError::Cancelled)
        );
        assert!(h.sound.songs.lock_or_recover().is_empty());
        assert!(h.media.cuts.lock_or_recover().is_empty());
        assert_eq!(h.steps.step(SOUND).status, "running");
    }

    #[tokio::test(start_paused = true)]
    async fn cancels_the_render_task_when_the_run_is_stopped_during_it() {
        let h = harness(FakeSound::default());
        h.media
            .renders(vec![task(TaskState::Running, Some(0.0), None, None)]);
        *h.media.stop.lock_or_recover() = Some(h.io.cancel.clone());
        assert_eq!(
            finish_made(&h, &silent(spec(10.0))).await,
            Err(StageError::Cancelled)
        );
        assert_eq!(*h.media.cancelled.lock_or_recover(), ["r1"]);
        assert_eq!(report(&h), None);
    }
}
