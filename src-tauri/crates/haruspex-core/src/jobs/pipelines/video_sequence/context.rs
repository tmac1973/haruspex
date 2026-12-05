//! What the spec turn is told, and what the validator checks against: the
//! clips and pictures in the episode folder, the video model's limits and
//! what it can do, and which backends are set up.
//!
//! Ports `src/lib/agent/jobs/types/video-sequence/context.ts`.

use std::collections::HashSet;

use super::config::{SectionStart, VideoSequenceConfig};
use super::io::RunIo;
use super::pick::{
    capability_words, others_can, pick_speaking_model, pick_video_model, PickedModel,
};
use super::speaking::speaking_format;
use super::spec::project_format;
use super::stage_ask::fixed1;
use super::stage_error::StageError;
use super::validate::{SpeakingInstance, ValidateContext};
use crate::job_media::MusicPlace;
use crate::job_video::{fit_clip, VideoCaps, VideoError, VideoErrorKind};

/// A clip in the episode folder (`EpisodeClip`).
#[derive(Clone, Debug, PartialEq)]
pub struct EpisodeClip {
    /// Relative to the episode folder.
    pub path: String,
    pub secs: f64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub sound: bool,
}

/// Everything the spec turn and the validator need (`SpecContext`).
#[derive(Clone, Debug, PartialEq)]
pub struct SpecContext {
    pub video: PickedModel,
    /// The model speaking sections use, when there is one.
    pub speaking: Option<PickedModel>,
    /// The job leaves the video model to Automatic, so a clip it can't make
    /// may go to another.
    pub automatic: bool,
    pub validate: ValidateContext,
    pub clips: Vec<EpisodeClip>,
    pub images: Vec<String>,
    /// The whole context as the model reads it.
    pub text: String,
}

/// A picture the episode can start a section from (`IMAGE`).
fn is_image(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".webp"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

/// `path` without the episode folder in front, or `None` when it isn't
/// inside (`withinEpisode`).
fn within_episode(episode_dir: &str, path: &str) -> Option<String> {
    if episode_dir.is_empty() {
        return Some(path.to_string());
    }
    path.strip_prefix(&format!("{episode_dir}/"))
        .map(str::to_string)
}

/// Pictures in the episode folder and one level of subfolders
/// (`listImages`). A folder that can't be listed has none.
async fn list_images(io: &RunIo) -> Vec<String> {
    let episode = io.episode.as_str();
    let join = |a: &str, b: &str| {
        if a.is_empty() {
            b.to_string()
        } else {
            format!("{a}/{b}")
        }
    };
    let mut out = Vec::new();
    for e in io.list_dir(episode).await.unwrap_or_default() {
        if e.name.starts_with('.') {
            continue;
        }
        if !e.is_dir {
            if is_image(&e.name) {
                out.push(e.name);
            }
            continue;
        }
        if e.name == "renders" {
            continue;
        }
        let inner = io.list_dir(&join(episode, &e.name)).await;
        for i in inner.unwrap_or_default() {
            if !i.is_dir && is_image(&i.name) {
                out.push(format!("{}/{}", e.name, i.name));
            }
        }
    }
    out.sort();
    out
}

/// The clips in the episode folder (`listClips`).
async fn list_clips(io: &RunIo) -> Result<Vec<EpisodeClip>, String> {
    let probed = io.probe_folder().await?;
    Ok(probed
        .into_iter()
        .filter_map(|c| {
            Some(EpisodeClip {
                path: within_episode(&io.episode, &c.path)?,
                secs: c.secs,
                width: c.width,
                height: c.height,
                sound: c.sound,
            })
        })
        .collect())
}

/// The video model as the spec turn needs to know it (`instanceText`).
fn instance_text(model: &PickedModel) -> String {
    let caps = &model.caps;
    let longest = fit_clip(
        &caps.limits,
        &model.model.name,
        Some(1e6),
        false,
        caps.frame_step,
    );
    let words = capability_words(caps);
    let can = |c: &str| words.iter().any(|w| w == c);
    let secs = f64::from(longest.frames) / f64::from(longest.fps);
    let mut lines = vec![
        format!(
            "Video model: {}, {}×{} at {} fps.",
            model.model.name, longest.width, longest.height, longest.fps
        ),
        format!(
            "Its longest clip is {} s; longer sections are made of several clips, each continuing from the last.",
            fixed1(secs)
        ),
    ];
    lines.extend(continue_lines(caps, secs, longest.fps));
    lines.push(
        if can("start_image") {
            "It can start a clip from a picture."
        } else {
            "It cannot start from a picture."
        }
        .to_string(),
    );
    lines.push(
        if can("end_image") {
            "It can end a clip on a picture, so transitions between sections work."
        } else {
            "It cannot end a clip on a picture: use cuts or crossfades, not transitions."
        }
        .to_string(),
    );
    lines.push(
        if can("text") {
            "It can make a clip from a prompt alone."
        } else {
            "It needs a picture to start from."
        }
        .to_string(),
    );
    lines.join("\n")
}

/// On a model that continues clips with their sound, how to write words
/// into a generated section (`continueLines`): its prompt goes to each of
/// its clips, so quoted words are said in the first one only, and that clip
/// should end in silence for the next to carry on cleanly.
fn continue_lines(caps: &VideoCaps, secs: f64, fps: u32) -> Vec<String> {
    let Some(continues) = &caps.continues else {
        return Vec::new();
    };
    let mut lines = vec![
        "Each clip after the first carries on from the last second of the one before, picture and sound, so motion carries across the joins.".to_string(),
    ];
    if caps.sound {
        let room = (secs - f64::from(continues.overlap_frames) / f64::from(fps))
            .floor()
            .max(1.0);
        lines.push(format!(
            "A generated section's prompt is used for each of its clips. Words someone says go in double quotes, and are said in its first clip only: keep them under {room} s, so that clip ends in silence."
        ));
    }
    lines
}

/// What the model is told about speaking sections (`speakingText`).
fn speaking_text(speaking: Option<&PickedModel>) -> String {
    let Some(speaking) = speaking else {
        return "There is no speaking model: no speaking sections.".to_string();
    };
    let f = speaking_format(&speaking.caps.limits);
    format!(
        "Speaking sections (a person in a portrait saying lines) use {}: one clip per stretch of speech, up to {} s each at {} fps. Give each line a short id.",
        speaking.model.name,
        fixed1(f.secs),
        f.fps
    )
}

fn picking_failed(e: VideoError) -> StageError {
    if e.kind == VideoErrorKind::Cancelled {
        StageError::Cancelled
    } else {
        StageError::Failed(e.message)
    }
}

/// Everything the spec turn and the validator need, for `cfg` over `io`
/// (`buildSpecContext`). `settings_preset` is Settings → Video editing's
/// project format (`getSettings().videoPreset`).
pub async fn build_spec_context(
    io: &RunIo,
    cfg: &VideoSequenceConfig,
    settings_preset: &str,
) -> Result<SpecContext, StageError> {
    let host = io.video.as_ref();
    let video = pick_video_model(cfg, host).await.map_err(picking_failed)?;
    let speaking = pick_speaking_model(cfg, host)
        .await
        .map_err(picking_failed)?;
    let automatic = cfg.video_model_id.is_empty();
    let limits = video.caps.limits.clone();
    let (clips, images) = tokio::join!(list_clips(io), list_images(io));
    let clips = clips?;
    let image_backend = io
        .images
        .as_ref()
        .is_some_and(|h| h.drawing_model().is_some());
    let keyframes = image_backend && cfg.section_start == SectionStart::Still;
    let music_backend = io
        .sound
        .as_ref()
        .is_some_and(|s| s.music() != MusicPlace::None);
    let files: HashSet<String> = clips
        .iter()
        .map(|c| c.path.clone())
        .chain(images.iter().cloned())
        .collect();
    let mut validate = ValidateContext {
        instance: video.model.name.clone(),
        limits: limits.clone(),
        capabilities: capability_words(&video.caps),
        others_can: if automatic {
            others_can(&video, &host.models())
        } else {
            Vec::new()
        },
        image_backend,
        keyframes,
        music_backend,
        files,
        ..ValidateContext::default()
    };
    if let Some(speaking) = &speaking {
        validate.speaking = Some(SpeakingInstance {
            instance: speaking.model.name.clone(),
            limits: speaking.caps.limits.clone(),
            capabilities: capability_words(&speaking.caps),
        });
        let fit = fit_clip(
            &limits,
            &video.model.name,
            None,
            false,
            video.caps.frame_step,
        );
        validate.project_fps =
            Some(project_format((fit.width, fit.height, fit.fps), None, settings_preset).fps);
    }
    let clip_lines: Vec<String> = clips
        .iter()
        .map(|c| {
            let size = match (c.width, c.height) {
                (Some(w), Some(h)) if w > 0 && h > 0 => format!(", {w}×{h}"),
                _ => String::new(),
            };
            let sound = if c.sound { "" } else { ", no sound" };
            format!("- {}: {} s{size}{sound}", c.path, fixed1(c.secs))
        })
        .collect();
    let text = [
        instance_text(&video),
        if keyframes {
            "Each generated section opens on a keyframe still the image backend makes, unless it has a start_image."
        } else {
            "There are no keyframes: a generated section opens from its start_image, or from its prompt alone."
        }
        .to_string(),
        if music_backend {
            "Music generation is set up."
        } else {
            "There is no music generation: no music beds."
        }
        .to_string(),
        speaking_text(speaking.as_ref()),
        if keyframes {
            format!(
                "Re-anchor every {} clips unless the brief says otherwise.",
                cfg.reanchor_every
            )
        } else {
            "Set reanchor_every to 0: there are no stills to end clips on.".to_string()
        },
        if clip_lines.is_empty() {
            "There are no clips in the episode folder.".to_string()
        } else {
            format!(
                "Clips in the episode folder, which can be existing sections:\n{}",
                clip_lines.join("\n")
            )
        },
        if images.is_empty() {
            "There are no pictures in the episode folder.".to_string()
        } else {
            let list: Vec<String> = images.iter().map(|p| format!("- {p}")).collect();
            format!(
                "Pictures in the episode folder, which can be start images:\n{}",
                list.join("\n")
            )
        },
    ]
    .join("\n\n");
    Ok(SpecContext {
        video,
        speaking,
        automatic,
        validate,
        clips,
        images,
        text,
    })
}

#[cfg(test)]
pub(crate) mod fake {
    //! A video host with scripted models, for the stages' tests.

    use std::collections::HashMap;
    use std::sync::Mutex;

    use async_trait::async_trait;

    use crate::inference::CancellationToken;
    use crate::job_video::{
        JobVideoHost, VideoCaps, VideoError, VideoErrorKind, VideoJobHandle, VideoModel,
        VideoRequest, VideoResult, VideoUpdate,
    };
    use crate::sync_util::LockExt;

    type Fail = Box<dyn Fn(usize, &VideoRequest) -> Option<VideoError> + Send + Sync>;

    /// Models by id, each with its caps; every clip it makes is recorded.
    #[derive(Default)]
    pub struct FakeVideo {
        pub models: Vec<VideoModel>,
        pub caps: HashMap<String, VideoCaps>,
        /// Each clip asked for: the model named (`None` routed) and the request.
        pub sent: Mutex<Vec<(Option<String>, VideoRequest)>>,
        pub resumed: Mutex<Vec<VideoJobHandle>>,
        pub released: Mutex<Vec<VideoJobHandle>>,
        /// The nth request (from 1) fails with this.
        pub fail: Option<Fail>,
        /// Whether a resumed job is still on the server.
        pub resumes: bool,
    }

    impl FakeVideo {
        /// A model `id` with `caps`, known to Settings.
        pub fn with(mut self, id: &str, caps: VideoCaps) -> Self {
            self.models.push(VideoModel {
                id: id.into(),
                name: id.into(),
                backend: "llama-toolchest".into(),
                url: "http://box:3000".into(),
                caps: Some(caps.clone()),
            });
            self.caps.insert(id.into(), caps);
            self
        }

        pub fn titles(&self, model: Option<&str>) -> Vec<String> {
            self.sent
                .lock_or_recover()
                .iter()
                .filter(|(m, _)| m.as_deref() == model)
                .map(|(_, r)| r.title.clone())
                .collect()
        }

        pub fn requests(&self) -> Vec<VideoRequest> {
            self.sent
                .lock_or_recover()
                .iter()
                .map(|(_, r)| r.clone())
                .collect()
        }
    }

    pub fn made(req: &VideoRequest, model: &str) -> VideoResult {
        VideoResult {
            hash: "a".repeat(64),
            mime: "video/webm".into(),
            width: req.width,
            height: req.height,
            frames: req.frames,
            fps: f64::from(req.fps),
            seed: req.seed,
            model: model.into(),
            ..VideoResult::default()
        }
    }

    #[async_trait]
    impl JobVideoHost for FakeVideo {
        fn models(&self) -> Vec<VideoModel> {
            self.models.clone()
        }

        async fn capabilities(&self, model_id: &str) -> Result<VideoCaps, VideoError> {
            self.caps
                .get(model_id)
                .cloned()
                .ok_or_else(|| VideoError::new(VideoErrorKind::Unconfigured, "gone"))
        }

        async fn generate(
            &self,
            model_id: Option<&str>,
            request: &VideoRequest,
            on: &(dyn Fn(VideoUpdate) + Send + Sync),
            cancel: &CancellationToken,
        ) -> Result<(VideoResult, Option<VideoJobHandle>), VideoError> {
            if cancel.is_cancelled() {
                return Err(VideoError::cancelled());
            }
            let n = {
                let mut sent = self.sent.lock_or_recover();
                sent.push((model_id.map(str::to_string), request.clone()));
                sent.len()
            };
            if let Some(e) = self.fail.as_ref().and_then(|f| f(n, request)) {
                return Err(e);
            }
            let handle = VideoJobHandle {
                backend: "llama-toolchest".into(),
                id: format!("job-{n}"),
                ..VideoJobHandle::default()
            };
            on(VideoUpdate::Handed(handle.clone()));
            Ok((made(request, model_id.unwrap_or("routed")), Some(handle)))
        }

        async fn resume(
            &self,
            handle: &VideoJobHandle,
            request: &VideoRequest,
            _on: &(dyn Fn(VideoUpdate) + Send + Sync),
            _cancel: &CancellationToken,
        ) -> Result<VideoResult, VideoError> {
            self.resumed.lock_or_recover().push(handle.clone());
            if !self.resumes {
                return Err(VideoError::new(VideoErrorKind::Rejected, "no such job"));
            }
            Ok(VideoResult {
                hash: "b".repeat(64),
                has_audio: true,
                ..made(request, "ltx")
            })
        }

        async fn release(&self, handle: &VideoJobHandle) {
            self.released.lock_or_recover().push(handle.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use async_trait::async_trait;
    use serde_json::json;

    use super::super::config::config_defaults;
    use super::super::io::fake::{run_io, FakeMedia};
    use super::super::test_specs::{ltx_model, s2v_10s};
    use super::fake::FakeVideo;
    use super::*;
    use crate::inference::CancellationToken;
    use crate::job_images::{
        DrawingModel, ImageCapabilities, ImageError, ImageRequest, ImageResult, JobImageHost,
    };
    use crate::job_media::{JobSoundHost, SongRequest, Sound};

    struct Drawing;

    #[async_trait]
    impl JobImageHost for Drawing {
        fn drawing_model(&self) -> Option<DrawingModel> {
            Some(DrawingModel::default())
        }
        async fn capabilities(&self) -> ImageCapabilities {
            ImageCapabilities::default()
        }
        async fn generate(
            &self,
            _request: &ImageRequest,
            _cancel: &CancellationToken,
        ) -> Result<ImageResult, ImageError> {
            Ok(ImageResult::default())
        }
    }

    struct Music(MusicPlace);

    #[async_trait]
    impl JobSoundHost for Music {
        fn music(&self) -> MusicPlace {
            self.0
        }
        async fn music_tasks(&self, _cancel: &CancellationToken) -> Result<Vec<String>, String> {
            Ok(Vec::new())
        }
        async fn song(
            &self,
            _request: &SongRequest,
            _cancel: &CancellationToken,
        ) -> Result<Sound, String> {
            Err("no".into())
        }
        async fn speak(
            &self,
            _text: &str,
            _voice: Option<&str>,
            _cancel: &CancellationToken,
        ) -> Result<Sound, String> {
            Err("no".into())
        }
    }

    fn ltx_caps() -> VideoCaps {
        VideoCaps {
            text: true,
            start_image: true,
            end_image: true,
            ..ltx_model()
        }
    }

    fn folder(media: &FakeMedia) {
        media.answer(
            "video_probe_folder",
            Ok(json!({ "clips": [
                { "path": "ep1/intro.mp4", "durationSecs": 4.25,
                  "video": { "width": 1920, "height": 1080 }, "audio": [{}] },
                { "path": "ep1/b-roll/a.mp4", "durationSecs": 2.0, "audio": [] },
                { "path": "elsewhere/x.mp4", "durationSecs": 1.0, "audio": [] }
            ] })),
        );
        media.answer(
            "fs_list_dir",
            Ok(json!({ "entries": [
                { "name": "fox.PNG", "is_dir": false },
                { "name": ".hidden.png", "is_dir": false },
                { "name": "notes.txt", "is_dir": false },
                { "name": "pics", "is_dir": true },
                { "name": "renders", "is_dir": true }
            ] })),
        );
    }

    #[tokio::test]
    async fn tells_the_spec_turn_the_model_the_folder_and_the_backends() {
        let media = Arc::new(FakeMedia::default());
        folder(&media);
        let video = FakeVideo::default().with("ltx", ltx_caps());
        let mut io = run_io(media.clone(), Arc::new(video));
        io.images = Some(Arc::new(Drawing));
        io.sound = Some(Arc::new(Music(MusicPlace::Here)));
        let cfg = VideoSequenceConfig {
            episode_dir: "ep1".into(),
            speaking_model_id: "none".into(),
            ..config_defaults()
        };
        let c = build_spec_context(&io, &cfg, "1080p30").await.unwrap();
        assert_eq!(c.video.model.id, "ltx");
        assert!(c.automatic && c.speaking.is_none());
        assert_eq!(
            c.clips.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(),
            ["intro.mp4", "b-roll/a.mp4"]
        );
        // Every listing answers the same here, so pics/ holds the same names;
        // a hidden one counts only at the top, as the window has it.
        assert_eq!(c.images, ["fox.PNG", "pics/.hidden.png", "pics/fox.PNG"]);
        assert_eq!(
            media.called("fs_list_dir")[1],
            json!({ "workdir": "/w", "relPath": "ep1/pics" })
        );
        assert!(c.validate.keyframes && c.validate.image_backend && c.validate.music_backend);
        assert!(c.validate.files.contains("intro.mp4") && c.validate.files.contains("fox.PNG"));
        assert_eq!(
            c.validate.capabilities,
            ["text", "start_image", "end_image"]
        );
        assert!(c
            .text
            .starts_with("Video model: ltx, 1280×704 at 24 fps.\nIts longest clip is 5.0 s;"));
        assert!(c
            .text
            .contains("It can end a clip on a picture, so transitions"));
        assert!(c
            .text
            .contains("Each generated section opens on a keyframe still"));
        assert!(c.text.contains("Music generation is set up."));
        assert!(c
            .text
            .contains("There is no speaking model: no speaking sections."));
        assert!(c.text.contains("Re-anchor every 6 clips"));
        assert!(c
            .text
            .contains("- intro.mp4: 4.3 s, 1920×1080\n- b-roll/a.mp4: 2.0 s, no sound"));
        assert!(c
            .text
            .contains("start images:\n- fox.PNG\n- pics/.hidden.png"));
    }

    #[tokio::test]
    async fn says_what_is_missing_and_names_the_speaking_model() {
        let media = Arc::new(FakeMedia::default());
        let speaker = VideoCaps {
            speech: true,
            start_image: true,
            limits: s2v_10s(),
            ..VideoCaps::default()
        };
        let text_only = VideoCaps {
            text: true,
            ..ltx_model()
        };
        let video = FakeVideo::default()
            .with("ltx", text_only)
            .with("s2v", speaker);
        let mut io = run_io(media, Arc::new(video));
        io.sound = Some(Arc::new(Music(MusicPlace::None)));
        let cfg = VideoSequenceConfig {
            video_model_id: "ltx".into(),
            ..config_defaults()
        };
        let c = build_spec_context(&io, &cfg, "1080p30").await.unwrap();
        assert!(!c.automatic && c.validate.others_can.is_empty());
        assert_eq!(c.speaking.as_ref().unwrap().model.id, "s2v");
        assert_eq!(c.validate.speaking.as_ref().unwrap().instance, "s2v");
        // 1280×704 at 24 fps is 720p24, whatever Settings says.
        assert_eq!(c.validate.project_fps, Some(24));
        assert!(!c.validate.keyframes && !c.validate.music_backend);
        assert!(c.text.contains("It cannot start from a picture."));
        assert!(c.text.contains("use cuts or crossfades, not transitions."));
        assert!(c.text.contains("There are no keyframes"));
        assert!(c
            .text
            .contains("There is no music generation: no music beds."));
        assert!(c
            .text
            .contains("use s2v: one clip per stretch of speech, up to 10.0 s each at 16 fps."));
        assert!(c.text.contains("Set reanchor_every to 0"));
        assert!(c.text.contains("There are no clips in the episode folder."));
        assert!(c
            .text
            .contains("There are no pictures in the episode folder."));
    }
}
