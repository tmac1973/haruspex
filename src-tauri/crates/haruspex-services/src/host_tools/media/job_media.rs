//! Sound and the app's media commands for jobs: the core's
//! [`JobSoundHost`] and [`JobMediaHost`].
//!
//! - [`AppJobSound`] makes a song on Settings → Music generation's
//!   llama-toolchest server or ace-server (a plain one, or a `repaint` of a
//!   cached song, which lengthens it), measured as the window's
//!   `measuredSong` does, and speaks a line with Settings → Audio → Speech
//!   engine (`speak.ts`). A backend Rust doesn't know is the window's:
//!   [`MusicPlace::NeedsWindow`].
//! - [`AppJobMedia`] runs one of [`MEDIA_COMMANDS`] with the JSON the
//!   window's `invoke` sends, filling in `overrides` and `settings` from
//!   Settings → Video editing (`videoOverrides`, `videoSettings`) when the
//!   job leaves them out.

use std::sync::Arc;

use async_trait::async_trait;
use haruspex_core::db::{InstanceDb, UserDb};
use haruspex_core::inference::CancellationToken;
use haruspex_core::job_media::{
    JobMediaHost, JobSoundHost, MusicPlace, SongRequest, Sound, MEDIA_COMMANDS,
};
use haruspex_core::scope::UserScope;
use haruspex_core::HostFor;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::Value;

use super::music::{make_job_song, POLL};
use super::speech::{engine_of, speak_for, SpeechArgs};
use super::MediaHost;
use super::{setting, text_setting};
use crate::video::binaries::BinaryOverrides;
use crate::video::project::VideoSettings;

/// Settings → Video editing's tools (`videoOverrides`).
pub fn video_overrides(db: &InstanceDb) -> BinaryOverrides {
    let read = |key: &str| {
        setting(db, key)
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    };
    BinaryOverrides {
        ffmpeg: text_setting(db, "videoFfmpegPath"),
        ffprobe: text_setting(db, "videoFfprobePath"),
        melt: text_setting(db, "videoMeltPath"),
        ffmpeg_choice: read("videoFfmpegChoice"),
        melt_choice: read("videoMeltChoice"),
    }
}

/// Settings → Video editing, as the window passes it (`videoSettings`).
pub fn video_settings(db: &InstanceDb) -> VideoSettings {
    VideoSettings {
        overrides: video_overrides(db),
        editor: setting(db, "videoEditor")
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default(),
        intro: text_setting(db, "videoIntroPath"),
        outro: text_setting(db, "videoOutroPath"),
        preset: text_setting(db, "videoPreset"),
    }
}

/// Where Settings → Music generation's songs are made: here when a music
/// model that is on runs here, none with no model on.
pub fn music_place(db: &InstanceDb) -> MusicPlace {
    let on = super::music_models::backends_on(db);
    if on.is_empty() {
        MusicPlace::None
    } else if on.iter().any(|b| super::music_models::runs_here(b)) {
        MusicPlace::Here
    } else {
        MusicPlace::NeedsWindow
    }
}

/// The app's music and speech, as a job reaches them.
pub struct AppJobSound {
    host: MediaHost,
    db: InstanceDb,
    /// Whose tables what a job makes is kept in: the run's owner.
    user: UserDb,
}

impl AppJobSound {
    /// What the music models that run here can do, together: a task only a
    /// model that takes no song runs is a new song, nothing more.
    async fn tasks_here(&self) -> Result<Vec<String>, String> {
        use super::music_models::{caps_of, entries_on, place_of, runs_here};
        let mut tasks: Vec<String> = Vec::new();
        let mut last_error = None;
        for entry in entries_on(&self.db)
            .into_iter()
            .filter(|e| runs_here(&e.backend))
        {
            let caps = match entry.caps.clone() {
                Some(caps) => caps,
                None => match caps_of(&place_of(&self.db, &entry).await).await {
                    Ok(caps) => caps,
                    Err(e) => {
                        last_error = Some(e);
                        continue;
                    }
                },
            };
            let usable = if caps.uploads {
                caps.tasks
            } else {
                vec!["text2music".to_string()]
            };
            for t in usable {
                if !tasks.contains(&t) {
                    tasks.push(t);
                }
            }
        }
        match (tasks.is_empty(), last_error) {
            (true, Some(e)) => Err(e),
            _ => Ok(tasks),
        }
    }

    fn needs_here(&self) -> Result<(), String> {
        match music_place(&self.db) {
            MusicPlace::Here => Ok(()),
            MusicPlace::None => {
                Err("Music generation is not set up — Settings → Music generation.".into())
            }
            MusicPlace::NeedsWindow => {
                Err("This music server needs the Haruspex window open on this computer.".into())
            }
        }
    }
}

/// How long a cached song is: a WAV's header, else ffprobe; `None` when
/// neither can tell (`measuredSong`).
async fn measured(
    (db, user): (&InstanceDb, &UserDb),
    dir: &std::path::Path,
    hash: &str,
) -> Option<f64> {
    let path = crate::audio_cache::store::cached_path(user, dir, hash).ok()?;
    let bytes = std::fs::read(&path).ok()?;
    measured_file(db, &path, &bytes).await
}

/// How long the song at `path`, whose bytes are `bytes`, is: a WAV's header,
/// else ffprobe; `None` when neither can tell.
pub async fn measured_file(db: &InstanceDb, path: &std::path::Path, bytes: &[u8]) -> Option<f64> {
    if bytes.starts_with(b"RIFF") {
        let secs = crate::speech_server::wav_seconds(bytes);
        return (secs > 0.0).then_some(secs);
    }
    let found = crate::video::binaries::resolve(&video_overrides(db)).await;
    let ffprobe = found.require(crate::video::binaries::Tool::Ffprobe).ok()?;
    crate::video::probe::probe_file(ffprobe, path, "song".into())
        .await
        .ok()
        .map(|clip| clip.duration_secs)
        .filter(|secs| *secs > 0.0)
}

#[async_trait]
impl JobSoundHost for AppJobSound {
    fn music(&self) -> MusicPlace {
        music_place(&self.db)
    }

    async fn music_tasks(&self, cancel: &CancellationToken) -> Result<Vec<String>, String> {
        self.needs_here()?;
        tokio::select! {
            _ = cancel.cancelled() => Err("Cancelled.".into()),
            got = self.tasks_here() => got,
        }
    }

    async fn song(
        &self,
        request: &SongRequest,
        cancel: &CancellationToken,
    ) -> Result<Sound, String> {
        self.needs_here()?;
        let dir = self.host.audio_dir()?;
        use super::music_models::{pick, Need, Place};
        let need = match request.repaint {
            Some(_) => Need {
                task: "repaint",
                uploads: true,
            },
            None => Need::new_song(false),
        };
        let (hash, said) = match pick(&self.db, need, None).await?.1 {
            Place::Ace(ace) => {
                super::music_ace::make_job_song(&ace, request, (&self.user, &dir), cancel, POLL)
                    .await?
            }
            Place::Toolchest { server, model } => {
                make_job_song(&server, &model, request, (&self.user, &dir), cancel, POLL).await?
            }
        };
        // The server says the length it planned; the file says the truth.
        let secs = measured((&self.db, &self.user), &dir, &hash)
            .await
            .or(said)
            .unwrap_or(request.duration_sec);
        Ok(Sound { hash, secs })
    }

    async fn speak(
        &self,
        text: &str,
        voice: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<Sound, String> {
        let args = SpeechArgs {
            text: text.to_string(),
            voice: voice.map(str::to_string),
            speed: 1.0,
            seed: None,
            title: String::new(),
            path: String::new(),
            overwrite: false,
            notes: Vec::new(),
        };
        let engine = engine_of(&self.db);
        let spoken = speak_for(
            &self.host,
            (&self.db, &self.user),
            &args,
            engine,
            (None, None),
            video_overrides(&self.db),
        );
        tokio::select! {
            _ = cancel.cancelled() => Err("Cancelled.".into()),
            made = spoken => made.map(|m| Sound { hash: m.hash, secs: m.seconds }),
        }
    }
}

/// The app's video and audio commands, as a job runs them.
pub struct AppJobMedia {
    host: MediaHost,
    db: InstanceDb,
    /// Whose tables what a job makes is kept in: the run's owner.
    user: UserDb,
}

fn arg<T: DeserializeOwned>(name: &str, args: &Value) -> Result<T, String> {
    serde_json::from_value(args.clone()).map_err(|e| format!("{name}: {e}"))
}

fn answer<T: serde::Serialize>(out: T) -> Result<Value, String> {
    serde_json::to_value(out).map_err(|e| e.to_string())
}

/// `args` with `overrides` and `settings` from Settings when absent; a
/// render's `request` too, which carries its own.
pub fn with_settings(mut args: Value, settings: &VideoSettings) -> Value {
    if let Some(request) = args.get_mut("request").and_then(Value::as_object_mut) {
        if request.contains_key("owner") && !request.contains_key("settings") {
            request.insert(
                "settings".into(),
                serde_json::to_value(settings).unwrap_or_default(),
            );
        }
    }
    if let Some(map) = args.as_object_mut() {
        if !map.contains_key("overrides") {
            map.insert(
                "overrides".into(),
                serde_json::to_value(&settings.overrides).unwrap_or_default(),
            );
        }
        if !map.contains_key("settings") {
            map.insert(
                "settings".into(),
                serde_json::to_value(settings).unwrap_or_default(),
            );
        }
    }
    args
}

/// One command's arguments, decoded as its `invoke` sends them.
enum Call {
    ListDir {
        workdir: String,
        rel_path: String,
    },
    Binaries(BinaryOverrides),
    ProbeFolder {
        folder: Folder,
        overrides: BinaryOverrides,
    },
    EnsureEpisode(Folder),
    Frames(WithSettings<crate::video::ops::FrameRequest>),
    Still(WithSettings<crate::video::ops::StillRequest>),
    Cut(WithSettings<crate::video::project::CutSpec>),
    Render(crate::video::tasks::RenderRequest),
    TaskList(Option<String>),
    TaskCancel(String),
    TaskNotices(String),
    SaveAudio(Save),
    ImportAudio(Import),
    Join(Join<crate::video::ops::AudioSlice>),
    Crossfade(Join<String>),
    Silences(Silences),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Folder {
    working_dir: String,
    episode: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WithSettings<R> {
    working_dir: String,
    episode: String,
    #[serde(alias = "spec")]
    request: R,
    settings: VideoSettings,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Save {
    hash: String,
    workdir: String,
    rel_path: String,
}

/// A file in the working folder into the audio cache, for no chat.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Import {
    working_dir: String,
    path: String,
    overrides: BinaryOverrides,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Join<P> {
    working_dir: String,
    parts: Vec<P>,
    out: String,
    #[serde(default)]
    crossfade_secs: f64,
    overrides: BinaryOverrides,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Silences {
    working_dir: String,
    path: String,
    min_secs: f64,
    overrides: BinaryOverrides,
}

/// `name`'s arguments, or what is wrong with them.
fn decode(name: &str, args: &Value) -> Result<Call, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Listing {
        workdir: String,
        rel_path: String,
    }
    #[derive(Deserialize)]
    struct Probe {
        #[serde(flatten)]
        folder: Folder,
        overrides: BinaryOverrides,
    }
    #[derive(Deserialize)]
    struct Render {
        request: crate::video::tasks::RenderRequest,
    }
    #[derive(Deserialize)]
    struct Owner {
        owner: Option<String>,
    }
    #[derive(Deserialize)]
    struct NamedOwner {
        owner: String,
    }
    #[derive(Deserialize)]
    struct Id {
        id: String,
    }
    Ok(match name {
        "fs_list_dir" => {
            let a: Listing = arg(name, args)?;
            Call::ListDir {
                workdir: a.workdir,
                rel_path: a.rel_path,
            }
        }
        "video_binaries_status" => {
            #[derive(Deserialize)]
            struct Tools {
                overrides: BinaryOverrides,
            }
            Call::Binaries(arg::<Tools>(name, args)?.overrides)
        }
        "video_probe_folder" => {
            let a: Probe = arg(name, args)?;
            Call::ProbeFolder {
                folder: a.folder,
                overrides: a.overrides,
            }
        }
        "video_episode_ensure" => Call::EnsureEpisode(arg(name, args)?),
        "video_frames" => Call::Frames(arg(name, args)?),
        "video_still_extract" => Call::Still(arg(name, args)?),
        "video_project_cut" => Call::Cut(arg(name, args)?),
        "video_render_start" => Call::Render(arg::<Render>(name, args)?.request),
        "task_list" => Call::TaskList(arg::<Owner>(name, args)?.owner),
        "task_cancel" => Call::TaskCancel(arg::<Id>(name, args)?.id),
        "task_take_notices" => Call::TaskNotices(arg::<NamedOwner>(name, args)?.owner),
        "audio_save_in_folder" => Call::SaveAudio(arg(name, args)?),
        "audio_cache_import" => Call::ImportAudio(arg(name, args)?),
        "audio_join" => Call::Join(arg(name, args)?),
        "audio_crossfade_join" => Call::Crossfade(arg(name, args)?),
        "audio_silences" => Call::Silences(arg(name, args)?),
        other => return Err(unknown(other)),
    })
}

impl AppJobMedia {
    /// Run a decoded call.
    async fn run(&self, call: Call) -> Result<Value, String> {
        use crate::video::ops as video;
        let tasks = || {
            self.host
                .tasks
                .clone()
                .ok_or("Background tasks aren't available while Haruspex is starting.")
        };
        match call {
            Call::ListDir { workdir, rel_path } => {
                answer(crate::fs_tools::path::fs_list_dir(workdir, rel_path).await?)
            }
            Call::Binaries(overrides) => answer(video::video_binaries_status(overrides).await),
            Call::ProbeFolder { folder, overrides } => answer(
                video::video_probe_folder(folder.working_dir, folder.episode, overrides).await?,
            ),
            Call::EnsureEpisode(a) => {
                answer(video::video_episode_ensure(a.working_dir, a.episode)?)
            }
            Call::Frames(a) => {
                answer(video::video_frames(a.working_dir, a.episode, a.request, a.settings).await?)
            }
            Call::Still(a) => answer(
                video::still_extract(a.working_dir, a.episode, a.request, a.settings, |hash| {
                    video::cached_clip(&self.user, self.host.audio_dir(), hash)
                })
                .await?,
            ),
            Call::Cut(a) => answer(
                video::video_project_cut(a.working_dir, a.episode, a.request, a.settings).await?,
            ),
            Call::Render(request) => {
                let videos = self
                    .host
                    .video_tasks
                    .clone()
                    .ok_or("Rendering isn't available while Haruspex is starting.")?;
                answer(video::video_render_start(&tasks()?, &videos, request).await?)
            }
            Call::TaskList(owner) => answer(tasks()?.list(owner.as_deref())),
            Call::TaskCancel(id) => answer(tasks()?.cancel(&id)),
            Call::TaskNotices(owner) => answer(tasks()?.take_notices(&owner)),
            Call::SaveAudio(a) => {
                let dir = self.host.audio_dir()?;
                let to = crate::fs_tools::resolve_in_workdir(
                    std::path::Path::new(&a.workdir),
                    &a.rel_path,
                )?;
                crate::audio_cache::store::save_in_folder(&self.user, &dir, &a.hash, &to)?;
                Ok(Value::Null)
            }
            Call::ImportAudio(a) => {
                let dir = self.host.audio_dir()?;
                let stored = crate::media_files::import_audio_in(
                    &self.user,
                    &dir,
                    &a.working_dir,
                    &a.path,
                    (None, None),
                    &a.overrides,
                )
                .await?;
                answer(stored)
            }
            Call::Join(a) => {
                answer(video::audio_join(a.working_dir, a.parts, a.out, a.overrides).await?)
            }
            Call::Crossfade(a) => {
                video::audio_crossfade_join(
                    a.working_dir,
                    a.parts,
                    a.crossfade_secs,
                    a.out,
                    a.overrides,
                )
                .await?;
                Ok(Value::Null)
            }
            Call::Silences(a) => {
                answer(video::audio_silences(a.working_dir, a.path, a.min_secs, a.overrides).await?)
            }
        }
    }
}

fn unknown(name: &str) -> String {
    format!("{name} is not a media command a job can run.")
}

#[async_trait]
impl JobMediaHost for AppJobMedia {
    async fn command(
        &self,
        name: &str,
        args: Value,
        cancel: &CancellationToken,
    ) -> Result<Value, String> {
        if !MEDIA_COMMANDS.contains(&name) {
            return Err(unknown(name));
        }
        let call = decode(name, &with_settings(args, &video_settings(&self.db)))?;
        tokio::select! {
            _ = cancel.cancelled() => Err("Cancelled.".into()),
            out = self.run(call) => out,
        }
    }
}

/// The hosts as the core takes them.
pub fn hosts(
    host: MediaHost,
    db: InstanceDb,
) -> (HostFor<dyn JobSoundHost>, HostFor<dyn JobMediaHost>) {
    let (sound_host, sound_db) = (host.clone(), db.clone());
    (
        Arc::new(move |scope: &UserScope| {
            Arc::new(AppJobSound {
                host: sound_host.for_scope(scope),
                db: sound_db.clone(),
                user: scope.db.clone(),
            }) as Arc<dyn JobSoundHost>
        }),
        Arc::new(move |scope: &UserScope| {
            Arc::new(AppJobMedia {
                host: host.for_scope(scope),
                db: db.clone(),
                user: scope.db.clone(),
            }) as Arc<dyn JobMediaHost>
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use haruspex_core::settings::{get_section_value, put_section_value, section_for_app_key};
    use serde_json::json;

    fn set(db: &InstanceDb, key: &str, value: Value) {
        let section = section_for_app_key(key);
        let mut all = get_section_value(db, section)
            .unwrap()
            .unwrap_or_else(|| json!({}));
        all[key] = value;
        put_section_value(db, section, &all).unwrap();
    }

    #[test]
    fn settings_fill_in_only_what_the_job_left_out() {
        let settings = VideoSettings {
            preset: "fast".into(),
            ..VideoSettings::default()
        };
        let filled = with_settings(json!({ "workingDir": "/w" }), &settings);
        assert_eq!(filled["settings"]["preset"], "fast");
        assert!(filled["overrides"].is_object());
        let own = with_settings(json!({ "overrides": { "ffmpeg": "/x" } }), &settings);
        assert_eq!(own["overrides"]["ffmpeg"], "/x");
    }

    #[test]
    fn settings_are_read_as_the_window_reads_them() {
        let db = InstanceDb::open_in_memory();
        assert_eq!(music_place(&db), MusicPlace::None);
        for (key, value) in [
            ("videoFfmpegPath", json!("/opt/ffmpeg")),
            ("videoMeltChoice", json!("system")),
            ("videoEditor", json!("kdenlive")),
            ("videoIntroPath", json!("intro.mp4")),
            (
                "musicModels",
                json!([{ "id": "a", "backend": "ace-server" }]),
            ),
        ] {
            set(&db, key, value);
        }
        let settings = video_settings(&db);
        assert_eq!(settings.overrides.ffmpeg, "/opt/ffmpeg");
        assert_eq!(
            serde_json::to_value(settings.overrides.melt_choice).unwrap(),
            json!("system")
        );
        assert_eq!(
            serde_json::to_value(settings.editor).unwrap(),
            json!("kdenlive")
        );
        assert_eq!(settings.intro, "intro.mp4");
        assert_eq!(music_place(&db), MusicPlace::Here);
        let one = |backend: &str, disabled: bool| json!([{ "id": "a", "backend": backend, "disabled": disabled }]);
        set(&db, "musicModels", one("llama-toolchest", false));
        assert_eq!(music_place(&db), MusicPlace::Here);
        set(&db, "musicModels", one("something-new", false));
        assert_eq!(music_place(&db), MusicPlace::NeedsWindow);
        set(&db, "musicModels", one("llama-toolchest", true));
        assert_eq!(music_place(&db), MusicPlace::None);
    }

    /// Each command's arguments as the job's TypeScript sends them, without
    /// `overrides` and `settings`, which the host fills in.
    fn as_the_job_sends(name: &str) -> Value {
        let folder = json!({ "workingDir": "/w", "episode": "ep1" });
        let with = |extra: Value| {
            let mut v = folder.clone();
            for (k, x) in extra.as_object().unwrap() {
                v[k] = x.clone();
            }
            v
        };
        match name {
            "fs_list_dir" => json!({ "workdir": "/w", "relPath": "." }),
            "video_binaries_status" => json!({}),
            "video_probe_folder" | "video_episode_ensure" => folder,
            "video_frames" => with(json!({ "request": {
                "path": "ep1/clips/a.mp4", "times": [0.5, 1.5], "everySecs": null,
                "timelineTimes": null, "project": null,
                "images": [{ "path": "ep1/key.png", "label": "keyframe" }]
            } })),
            "video_still_extract" => with(json!({ "request": {
                "path": "ep1/clips/a.mp4", "videoHash": null, "which": "last",
                "atSecs": null, "out": "ep1/stills/a.png"
            } })),
            "video_project_cut" => with(json!({
                "spec": serde_json::to_value(crate::video::project::CutSpec::default()).unwrap()
            })),
            "video_render_start" => json!({ "request": {
                "workingDir": "/w", "episode": "ep1", "project": null,
                "owner": "job:7", "encoder": "libx264"
            } }),
            "task_list" | "task_take_notices" => json!({ "owner": "job:7" }),
            "task_cancel" => json!({ "id": "t1" }),
            "audio_save_in_folder" => {
                json!({ "hash": "h", "workdir": "/w", "relPath": "ep1/a.wav" })
            }
            "audio_cache_import" => json!({
                "workingDir": "/w", "path": "ep1/speech/l1.wav",
                "conversationId": null, "codeSessionId": null
            }),
            "audio_join" => json!({
                "workingDir": "/w", "out": "ep1/n.wav",
                "parts": [{ "path": "ep1/a.wav", "fromSecs": 0.0, "toSecs": 1.5 }]
            }),
            "audio_crossfade_join" => json!({
                "workingDir": "/w", "parts": ["ep1/a.mp3", "ep1/b.mp3"],
                "crossfadeSecs": 2.0, "out": "ep1/bed.wav"
            }),
            "audio_silences" => json!({ "workingDir": "/w", "path": "ep1/a.wav", "minSecs": 0.25 }),
            other => panic!("no example for {other}"),
        }
    }

    #[test]
    fn each_command_decodes_what_the_job_sends() {
        let settings = VideoSettings::default();
        for name in MEDIA_COMMANDS {
            let args = with_settings(as_the_job_sends(name), &settings);
            if let Err(e) = decode(name, &args) {
                panic!("{name}: {e}");
            }
        }
        // Filled in for a render, inside its request.
        let render = with_settings(as_the_job_sends("video_render_start"), &settings);
        assert!(render["request"]["settings"].is_object());
        // What is wrong is said with the command's name.
        let bad = decode("audio_silences", &json!({ "workingDir": "/w" }))
            .err()
            .unwrap();
        assert!(bad.starts_with("audio_silences: missing field"), "{bad}");
        assert!(decode("rm_rf", &json!({})).is_err());
    }

    /// The cut spec the core's video sequence job builds is one the app's
    /// `video_project_cut` reads, with every field filled in.
    #[test]
    fn the_core_s_cut_spec_reads_as_the_app_s() {
        use haruspex_core::jobs::pipelines::video_sequence::assemble as core;
        use haruspex_core::jobs::pipelines::video_sequence::spec::Fit;
        let cut = core::CutSpec {
            project: Some("ep1/ep1.mlt".into()),
            editor: Some(core::Format::Kdenlive),
            preset: Some("720p24".into()),
            intro: Some(core::EndClip::Settings(true)),
            outro: Some(core::EndClip::Path("outro.mp4".into())),
            items: vec![core::CutItemSpec {
                path: Some("ep1/generated/snow-01.webm".into()),
                in_frame: Some(1),
                out_frame: Some(143),
                crossfade_secs: Some(1.0),
                fit: Some(Fit::Crop {
                    x: 0.0,
                    y: 0.1,
                    w: 1.0,
                    h: 0.8,
                }),
                gain_ranges: Some(vec![core::RangeSpec {
                    from_secs: 0.0,
                    to_secs: 5.04,
                    gain_db: -70.0,
                }]),
                ..core::CutItemSpec::default()
            }],
            audio: Some(vec![core::CutAudioSpec {
                path: Some("ep1/music/piano.mp3".into()),
                at_secs: Some(0.0),
                lufs: Some(-30.0),
                ..core::CutAudioSpec::default()
            }]),
            crossfade_secs: None,
            normalize: Some(true),
        };
        let json = serde_json::to_value(&cut).unwrap();
        let app: crate::video::project::CutSpec = serde_json::from_value(json.clone()).unwrap();
        // Nothing is lost on the way: the app writes back what the core sent.
        assert_eq!(serde_json::to_value(&app).unwrap(), json);
        // And it goes through the job's command as the window's does.
        let args = with_settings(
            json!({ "workingDir": "/w", "episode": "ep1", "spec": json }),
            &VideoSettings::default(),
        );
        assert!(decode("video_project_cut", &args).is_ok());
    }

    #[test]
    fn every_command_a_job_may_run_is_one_the_window_registers() {
        let registered = include_str!("../../../../../src/lib.rs");
        for name in MEDIA_COMMANDS {
            assert!(
                registered.contains(name),
                "{name} is not a registered command"
            );
        }
        assert_eq!(
            unknown("rm_rf"),
            "rm_rf is not a media command a job can run."
        );
    }
}
