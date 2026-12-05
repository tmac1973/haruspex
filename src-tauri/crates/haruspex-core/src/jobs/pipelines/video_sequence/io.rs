//! What the stages reach outside the core for, in one place: the host's
//! video, image and sound models and its media commands, behind typed calls
//! that take paths in the episode folder, as the window's stages call
//! `invoke` with `files.path(rel)`.
//!
//! Each call runs one of `job_media::MEDIA_COMMANDS` with the arguments the
//! window sends. The host fills in Settings → Video editing's tools and
//! format, so none are passed here. A stopped run drops the call, except
//! `task_cancel` and `task_take_notices`, which a stop needs.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::{json, Value};

use super::files::RunFiles;
use super::stage_error::StageError;
use crate::db::types::BackgroundTask;
use crate::inference::CancellationToken;
use crate::job_images::JobImageHost;
use crate::job_media::{JobMediaHost, JobSoundHost};
use crate::job_video::JobVideoHost;

/// Said when the core has no host for the app's media commands.
pub const NO_MEDIA: &str =
    "The video sequence job needs the Haruspex app: this core has no media commands.";

/// Said when the core has no host for music and speech.
pub const NO_SOUND: &str =
    "The video sequence job needs the Haruspex app for music and speech: this core has none.";

/// The hosts a run uses, and where its files are.
#[derive(Clone)]
pub struct RunIo {
    pub video: Arc<dyn JobVideoHost>,
    /// `None` when the core has no image host: no keyframes.
    pub images: Option<Arc<dyn JobImageHost>>,
    /// `None` when the core has no sound host: no music or speech.
    pub sound: Option<Arc<dyn JobSoundHost>>,
    pub media: Arc<dyn JobMediaHost>,
    pub files: RunFiles,
    /// The job's working folder, as the commands take it.
    pub working_dir: String,
    /// The episode folder, relative to the working folder.
    pub episode: String,
    pub cancel: CancellationToken,
}

/// A clip in the episode folder, as `video_probe_folder` sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct ProbedClip {
    /// Relative to the working folder.
    pub path: String,
    pub secs: f64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub sound: bool,
}

/// One entry of a folder listing.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct DirEntry {
    pub name: String,
    pub is_dir: bool,
}

/// A numbered sheet of frames and pictures (`ContactSheet`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContactSheet {
    /// `data:image/jpeg;base64,…`
    pub data_url: String,
    pub tiles: Vec<SheetTile>,
}

/// One tile of a sheet: its number on it, and what it is when it is a
/// picture rather than a frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SheetTile {
    pub n: u32,
    pub label: Option<String>,
}

/// Which frame of a clip a still takes (`which` and `atSecs`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum StillAt {
    First,
    Last,
    Secs(f64),
}

/// A stretch of a WAV to join (`AudioSlice`), in seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioSlice {
    /// In the episode folder.
    pub path: String,
    pub from_secs: f64,
    pub to_secs: f64,
}

impl RunIo {
    /// Run `name` with `args`; its answer.
    pub async fn command(&self, name: &str, args: Value) -> Result<Value, String> {
        self.media.command(name, args, &self.cancel).await
    }

    /// Why a call failed: `Cancelled` once the run was stopped, since a
    /// stopped run's calls fail as dropped; else `e`.
    pub fn failed(&self, e: impl Into<StageError>) -> StageError {
        if self.cancel.is_cancelled() {
            StageError::Cancelled
        } else {
            e.into()
        }
    }

    /// The sound host, or why there is none.
    pub fn sound_host(&self) -> Result<&Arc<dyn JobSoundHost>, String> {
        self.sound.as_ref().ok_or_else(|| NO_SOUND.to_string())
    }

    fn folder(&self) -> Value {
        json!({ "workingDir": self.working_dir, "episode": self.episode })
    }

    fn with_folder(&self, extra: Value) -> Value {
        let mut args = self.folder();
        if let (Some(map), Some(more)) = (args.as_object_mut(), extra.as_object()) {
            for (k, v) in more {
                map.insert(k.clone(), v.clone());
            }
        }
        args
    }

    /// A folder in the working folder (`fs_list_dir`); `rel` is relative to
    /// the working folder, `.` for its top.
    pub async fn list_dir(&self, rel: &str) -> Result<Vec<DirEntry>, String> {
        let rel = if rel.is_empty() { "." } else { rel };
        let out = self
            .command(
                "fs_list_dir",
                json!({ "workdir": self.working_dir, "relPath": rel }),
            )
            .await?;
        serde_json::from_value(out.get("entries").cloned().unwrap_or(Value::Null))
            .map_err(|e| format!("fs_list_dir: {e}"))
    }

    /// Whether ffmpeg, ffprobe and melt were all found
    /// (`video_binaries_status`, as `videoAvailable` reads it).
    pub async fn video_tools_found(&self) -> Result<bool, String> {
        let out = self.command("video_binaries_status", json!({})).await?;
        Ok(["ffmpeg", "ffprobe", "melt"]
            .iter()
            .all(|t| out.get(*t).is_some_and(|v| !v.is_null())))
    }

    /// The clips in the episode folder (`video_probe_folder`).
    pub async fn probe_folder(&self) -> Result<Vec<ProbedClip>, String> {
        let out = self.command("video_probe_folder", self.folder()).await?;
        let clips = out
            .get("clips")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(clips
            .iter()
            .map(|c| {
                let size = |k: &str| {
                    c.pointer(&format!("/video/{k}"))
                        .and_then(Value::as_u64)
                        .and_then(|n| u32::try_from(n).ok())
                };
                ProbedClip {
                    path: c
                        .get("path")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    secs: c.get("durationSecs").and_then(Value::as_f64).unwrap_or(0.0),
                    width: size("width"),
                    height: size("height"),
                    sound: c
                        .get("audio")
                        .and_then(Value::as_array)
                        .is_some_and(|a| !a.is_empty()),
                }
            })
            .collect())
    }

    /// Make the episode folder when it isn't there (`video_episode_ensure`);
    /// whether it was made.
    pub async fn ensure_episode(&self) -> Result<bool, String> {
        let out = self.command("video_episode_ensure", self.folder()).await?;
        Ok(out.as_bool().unwrap_or(false))
    }

    /// Write one frame of `clip` as a PNG at `out` (`video_still_extract`);
    /// both in the episode folder.
    pub async fn still(&self, clip: &str, out: &str, at: StillAt) -> Result<(), String> {
        let (which, at_secs) = match at {
            StillAt::First => ("first", Value::Null),
            StillAt::Last => ("last", Value::Null),
            StillAt::Secs(s) => ("time", json!(s)),
        };
        let request = json!({
            "path": self.files.path(clip), "videoHash": null, "which": which,
            "atSecs": at_secs, "out": self.files.path(out)
        });
        self.command(
            "video_still_extract",
            self.with_folder(json!({ "request": request })),
        )
        .await
        .map(|_| ())
    }

    /// A contact sheet of `clip` at `times`, after `images` (each a path in
    /// the episode folder and its label) (`video_frames`).
    pub async fn frames(
        &self,
        clip: &str,
        times: &[f64],
        images: &[(String, String)],
    ) -> Result<ContactSheet, String> {
        let images: Vec<Value> = images
            .iter()
            .map(|(path, label)| json!({ "path": self.files.path(path), "label": label }))
            .collect();
        let request = json!({
            "path": self.files.path(clip), "times": times, "everySecs": null,
            "timelineTimes": null, "project": null, "images": images
        });
        let out = self
            .command(
                "video_frames",
                self.with_folder(json!({ "request": request })),
            )
            .await?;
        let data_url = out
            .get("dataUrl")
            .and_then(Value::as_str)
            .ok_or_else(|| "video_frames gave no picture.".to_string())?;
        let tiles = out
            .get("tiles")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|t| {
                Some(SheetTile {
                    n: u32::try_from(t.get("n")?.as_u64()?).ok()?,
                    label: t.get("label").and_then(Value::as_str).map(str::to_string),
                })
            })
            .collect();
        Ok(ContactSheet {
            data_url: data_url.to_string(),
            tiles,
        })
    }

    /// Write a cached clip or sound at `rel` in the episode folder
    /// (`audio_save_in_folder`: generated clips live in the audio cache).
    pub async fn save_cached(&self, hash: &str, rel: &str) -> Result<(), String> {
        self.command(
            "audio_save_in_folder",
            json!({ "hash": hash, "workdir": self.working_dir, "relPath": self.files.path(rel) }),
        )
        .await
        .map(|_| ())
    }

    /// A file in the episode folder into the audio cache
    /// (`audio_cache_import`); its hash.
    pub async fn import_audio(&self, rel: &str) -> Result<String, String> {
        let out = self
            .command(
                "audio_cache_import",
                json!({ "workingDir": self.working_dir, "path": self.files.path(rel) }),
            )
            .await?;
        out.get("hash")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| "audio_cache_import gave no hash.".to_string())
    }

    /// The silences of at least `min_secs` in a WAV (`audio_silences`).
    pub async fn silences(&self, rel: &str, min_secs: f64) -> Result<Vec<(f64, f64)>, String> {
        let out = self
            .command(
                "audio_silences",
                json!({ "workingDir": self.working_dir, "path": self.files.path(rel), "minSecs": min_secs }),
            )
            .await?;
        Ok(out
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| Some((r.get("start")?.as_f64()?, r.get("end")?.as_f64()?)))
            .collect())
    }

    /// Join stretches of WAVs into `out` (`audio_join`); its length.
    pub async fn join(&self, parts: &[AudioSlice], out: &str) -> Result<f64, String> {
        let parts: Vec<Value> = parts
            .iter()
            .map(|p| {
                json!({ "path": self.files.path(&p.path), "fromSecs": p.from_secs, "toSecs": p.to_secs })
            })
            .collect();
        let made = self
            .command(
                "audio_join",
                json!({ "workingDir": self.working_dir, "parts": parts, "out": self.files.path(out) }),
            )
            .await?;
        Ok(made.as_f64().unwrap_or(0.0))
    }

    /// Join songs end to end with crossfades into `out`
    /// (`audio_crossfade_join`).
    pub async fn crossfade_join(
        &self,
        parts: &[String],
        crossfade_secs: f64,
        out: &str,
    ) -> Result<(), String> {
        let parts: Vec<String> = parts.iter().map(|p| self.files.path(p)).collect();
        self.command(
            "audio_crossfade_join",
            json!({
                "workingDir": self.working_dir, "parts": parts,
                "crossfadeSecs": crossfade_secs, "out": self.files.path(out)
            }),
        )
        .await
        .map(|_| ())
    }

    /// Make or update the project from `spec` (`video_project_cut`); the
    /// command's answer (`CutResult`).
    pub async fn project_cut(&self, spec: &Value) -> Result<Value, String> {
        self.command(
            "video_project_cut",
            self.with_folder(json!({ "spec": spec })),
        )
        .await
    }

    /// Start rendering the project (`video_render_start`): `project` (or
    /// the episode's), for `owner`, with `encoder`.
    pub async fn render_start(
        &self,
        project: Option<&str>,
        owner: &str,
        encoder: &str,
    ) -> Result<BackgroundTask, String> {
        let request = json!({
            "workingDir": self.working_dir, "episode": self.episode,
            "project": project, "owner": owner, "encoder": encoder
        });
        let out = self
            .command("video_render_start", json!({ "request": request }))
            .await?;
        serde_json::from_value(out).map_err(|e| format!("video_render_start: {e}"))
    }

    /// The background tasks of `owner` (`task_list`).
    pub async fn tasks(&self, owner: &str) -> Result<Vec<BackgroundTask>, String> {
        let out = self.command("task_list", json!({ "owner": owner })).await?;
        serde_json::from_value(out).map_err(|e| format!("task_list: {e}"))
    }

    /// Ask a task to stop (`task_cancel`). It runs when the run was stopped
    /// too: that is how the stop reaches the task.
    pub async fn cancel_task(&self, id: &str) -> Result<(), String> {
        let args = json!({ "id": id });
        self.media
            .command("task_cancel", args, &CancellationToken::new())
            .await
            .map(|_| ())
    }

    /// Mark `owner`'s ended tasks heard (`task_take_notices`). It runs when
    /// the run was stopped too, so a stopped task's notice reaches no chat.
    pub async fn take_notices(&self, owner: &str) -> Result<(), String> {
        let args = json!({ "owner": owner });
        self.media
            .command("task_take_notices", args, &CancellationToken::new())
            .await
            .map(|_| ())
    }
}

#[cfg(test)]
pub(crate) mod fake {
    //! A media host that answers from a script and records each call.

    use std::collections::HashMap;
    use std::sync::Mutex;

    use async_trait::async_trait;

    use super::*;

    #[derive(Default)]
    pub struct FakeMedia {
        pub calls: Mutex<Vec<(String, Value)>>,
        /// What each command answers; `null` when not set.
        pub answers: Mutex<HashMap<String, Result<Value, String>>>,
    }

    impl FakeMedia {
        pub fn answer(&self, name: &str, value: Result<Value, String>) {
            self.answers.lock().unwrap().insert(name.into(), value);
        }

        pub fn called(&self, name: &str) -> Vec<Value> {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(n, _)| n == name)
                .map(|(_, a)| a.clone())
                .collect()
        }
    }

    #[async_trait]
    impl JobMediaHost for FakeMedia {
        async fn command(
            &self,
            name: &str,
            args: Value,
            _cancel: &CancellationToken,
        ) -> Result<Value, String> {
            assert!(
                crate::job_media::MEDIA_COMMANDS.contains(&name),
                "{name} is not a media command"
            );
            self.calls.lock().unwrap().push((name.into(), args));
            self.answers
                .lock()
                .unwrap()
                .get(name)
                .cloned()
                .unwrap_or(Ok(Value::Null))
        }
    }

    /// A sound host that records what it is asked. Songs are as long as
    /// asked; lines are 2 s.
    pub struct FakeSound {
        pub place: crate::job_media::MusicPlace,
        /// What `music_tasks` answers.
        pub tasks: Vec<String>,
        /// A song fails with this.
        pub fail: Option<String>,
        pub songs: Mutex<Vec<crate::job_media::SongRequest>>,
        /// Each line spoken, and its voice.
        pub said: Mutex<Vec<(String, Option<String>)>>,
    }

    impl Default for FakeSound {
        fn default() -> Self {
            Self {
                place: crate::job_media::MusicPlace::Here,
                tasks: vec!["text2music".into(), "repaint".into()],
                fail: None,
                songs: Mutex::default(),
                said: Mutex::default(),
            }
        }
    }

    #[async_trait]
    impl JobSoundHost for FakeSound {
        fn music(&self) -> crate::job_media::MusicPlace {
            self.place
        }

        async fn music_tasks(&self, _cancel: &CancellationToken) -> Result<Vec<String>, String> {
            Ok(self.tasks.clone())
        }

        async fn song(
            &self,
            request: &crate::job_media::SongRequest,
            _cancel: &CancellationToken,
        ) -> Result<crate::job_media::Sound, String> {
            if let Some(e) = &self.fail {
                return Err(e.clone());
            }
            let mut songs = self.songs.lock().unwrap();
            songs.push(request.clone());
            Ok(crate::job_media::Sound {
                hash: format!("song-{}", songs.len()),
                secs: request.duration_sec,
            })
        }

        async fn speak(
            &self,
            text: &str,
            voice: Option<&str>,
            _cancel: &CancellationToken,
        ) -> Result<crate::job_media::Sound, String> {
            let mut said = self.said.lock().unwrap();
            said.push((text.into(), voice.map(str::to_string)));
            Ok(crate::job_media::Sound {
                hash: format!("line-{}", said.len()),
                secs: 2.0,
            })
        }
    }

    /// A video host with no models, for runs that make no clips.
    pub struct NoVideo;

    #[async_trait]
    impl JobVideoHost for NoVideo {
        fn models(&self) -> Vec<crate::job_video::VideoModel> {
            Vec::new()
        }
        async fn capabilities(
            &self,
            _model_id: &str,
        ) -> Result<crate::job_video::VideoCaps, crate::job_video::VideoError> {
            Err(no_video())
        }
        async fn generate(
            &self,
            _model_id: Option<&str>,
            _request: &crate::job_video::VideoRequest,
            _on: &(dyn Fn(crate::job_video::VideoUpdate) + Send + Sync),
            _cancel: &CancellationToken,
        ) -> Result<
            (
                crate::job_video::VideoResult,
                Option<crate::job_video::VideoJobHandle>,
            ),
            crate::job_video::VideoError,
        > {
            Err(no_video())
        }
        async fn resume(
            &self,
            _handle: &crate::job_video::VideoJobHandle,
            _request: &crate::job_video::VideoRequest,
            _on: &(dyn Fn(crate::job_video::VideoUpdate) + Send + Sync),
            _cancel: &CancellationToken,
        ) -> Result<crate::job_video::VideoResult, crate::job_video::VideoError> {
            Err(no_video())
        }
        async fn release(&self, _handle: &crate::job_video::VideoJobHandle) {}
    }

    fn no_video() -> crate::job_video::VideoError {
        crate::job_video::VideoError::new(
            crate::job_video::VideoErrorKind::Unconfigured,
            crate::job_video::NOT_SET_UP,
        )
    }

    /// A run in the working folder `dir`, episode `ep1`, over `media` and
    /// `sound`, with no video models.
    pub fn run_io_in(
        dir: &std::path::Path,
        media: Arc<dyn JobMediaHost>,
        sound: Option<Arc<dyn JobSoundHost>>,
    ) -> RunIo {
        RunIo {
            video: Arc::new(NoVideo),
            images: None,
            sound,
            media,
            files: RunFiles::new(Some(dir), "ep1"),
            working_dir: dir.to_string_lossy().into_owned(),
            episode: "ep1".into(),
            cancel: CancellationToken::new(),
        }
    }

    /// A run in `/w`, episode `ep1`, over `media` and `video`.
    pub fn run_io(media: Arc<FakeMedia>, video: Arc<dyn JobVideoHost>) -> RunIo {
        RunIo {
            video,
            images: None,
            sound: None,
            media,
            files: RunFiles::new(Some(std::path::Path::new("/w")), "ep1"),
            working_dir: "/w".into(),
            episode: "ep1".into(),
            cancel: CancellationToken::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{run_io, FakeMedia, NoVideo};
    use super::*;

    #[tokio::test]
    async fn each_call_sends_what_the_window_s_stages_send() {
        let media = Arc::new(FakeMedia::default());
        let io = run_io(media.clone(), Arc::new(NoVideo));
        media.answer(
            "video_probe_folder",
            Ok(json!({ "clips": [
                { "path": "ep1/a.mp4", "durationSecs": 4.5, "sizeBytes": 1,
                  "video": { "width": 1280, "height": 720 }, "audio": [{}] },
                { "path": "ep1/b.mp4", "durationSecs": 2.0, "sizeBytes": 1,
                  "video": null, "audio": [] }
            ] })),
        );
        let clips = io.probe_folder().await.unwrap();
        assert_eq!(
            clips[0],
            ProbedClip {
                path: "ep1/a.mp4".into(),
                secs: 4.5,
                width: Some(1280),
                height: Some(720),
                sound: true
            }
        );
        assert!(!clips[1].sound && clips[1].width.is_none());

        io.still("generated/a-01.webm", "stills/a.png", StillAt::Secs(1.5))
            .await
            .unwrap();
        assert_eq!(
            media.called("video_still_extract")[0],
            json!({ "workingDir": "/w", "episode": "ep1", "request": {
                "path": "ep1/generated/a-01.webm", "videoHash": null, "which": "time",
                "atSecs": 1.5, "out": "ep1/stills/a.png"
            } })
        );

        media.answer(
            "audio_cache_import",
            Ok(json!({ "hash": "h1", "mime": "audio/wav", "bytes": 3 })),
        );
        assert_eq!(io.import_audio("speech/l1.wav").await.unwrap(), "h1");
        assert_eq!(
            media.called("audio_cache_import")[0],
            json!({ "workingDir": "/w", "path": "ep1/speech/l1.wav" })
        );

        media.answer("audio_silences", Ok(json!([{ "start": 0.5, "end": 1.0 }])));
        assert_eq!(
            io.silences("speech/l1.wav", 0.25).await.unwrap(),
            [(0.5, 1.0)]
        );

        io.join(
            &[AudioSlice {
                path: "speech/l1.wav".into(),
                from_secs: 0.0,
                to_secs: 1.5,
            }],
            "speech/w1.wav",
        )
        .await
        .unwrap();
        assert_eq!(
            media.called("audio_join")[0]["parts"][0],
            json!({ "path": "ep1/speech/l1.wav", "fromSecs": 0.0, "toSecs": 1.5 })
        );

        io.render_start(None, "job:7", "libx264").await.unwrap_err();
        assert_eq!(
            media.called("video_render_start")[0]["request"]["owner"],
            "job:7"
        );

        media.answer("video_frames", Err("ffmpeg is missing".into()));
        assert_eq!(
            io.frames("generated/a-01.webm", &[0.0, 1.0], &[])
                .await
                .unwrap_err(),
            "ffmpeg is missing"
        );
    }
}
