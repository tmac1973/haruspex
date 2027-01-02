//! Making speech, music, pictures and clips with no window open.
//!
//! The generation tools belong to the Desktop window, which holds the image
//! and video backends, the progress cards and the dialogs. While a window is
//! attached it answers every one of them. With none (the app in the tray, a
//! turn from another device) the tools here run the ones Rust can do
//! faithfully, by the same rules and with the same answers as the window's:
//!
//! - `generate_speech`, with the bundled Kokoro or a llama.cpp speech server;
//! - `generate_music`, on a llama-toolchest server;
//! - `generate_sound`, sound effects on a llama-toolchest server, which
//!   only Rust runs, with a window or without;
//! - `generate_3d_model` and `rig_3d_model`, 3D models from pictures and
//!   their skeletons on a llama-toolchest server, for the Code tab. Only
//!   Rust runs them too;
//! - `generate_image`, on llama-toolchest, Lemonade, the bundled engine,
//!   OpenRouter and ComfyUI, `edit_image` on those that edit, and
//!   `upscale_image` on an upscaler or an image model that upscales;
//! - `make_asset`, a sprite, icon or picture for a project's files, on the
//!   same image models. Only Rust runs it, with a window or without;
//! - `generate_video`, on llama-toolchest, OpenRouter and ComfyUI, and
//!   `upscale_video` on a llama-toolchest video upscaler.
//!
//! [`HeadlessMedia::tools`] is the one place that says which. A tool not
//! listed there is not offered without a window, and a call to it says the
//! window is needed.
//!
//! The same image backends draw a job's pictures in the core
//! ([`job_images`]), with what a job adds: a negative prompt, a sampler,
//! LoRAs, seamless textures and edits of a picture. The video router makes a job's clips there
//! too ([`job_video`]), with what a job adds: keeping a clip on the server
//! and continuing it. The 3D models make a job's there as well
//! ([`job_model3d`]).

pub mod background;
pub mod comfy_graph;
pub mod image;
pub mod image_caps;
pub mod image_comfy;
pub mod image_edit;
pub mod image_lemonade;
pub mod image_local;
pub mod image_openrouter;
pub mod image_task;
pub mod image_upscale;
pub mod job_images;
pub mod job_media;
pub mod job_model3d;
pub mod job_video;
pub mod make_asset;
pub mod model_3d;
pub mod music;
pub mod music_ace;
pub mod music_models;
pub mod music_source;
pub mod sound;
pub mod speech;
pub mod test_runs;
pub mod toolchest_job;
pub mod toolchest_pick;
pub mod video;
pub mod video_args;
pub mod video_comfy;
pub mod video_look;
pub mod video_openrouter;
pub mod video_project;
pub mod video_report;
pub mod video_speech;
pub mod video_speech_edits;
pub mod video_task;
pub mod video_toolchest;
pub mod video_upscale;

use std::path::PathBuf;

use haruspex_core::db::{InstanceDb, UserDb};
use haruspex_core::events::{CoreEvent, EventBus};
use haruspex_core::scope::UserPaths;
use haruspex_core::settings::{get_section_value, put_section_value, section_for_app_key};
use haruspex_core::time_util::now_ms;
use haruspex_core::tools::native::make_asset::{definition as make_asset_tool, MAKE_ASSET_TOOL};
use haruspex_core::tools::native::media_gen::generation_tool;
use haruspex_core::tools::native::model_3d_gen::{
    generate_definition, rig_definition, GENERATE_3D_MODEL, RIG_3D_MODEL,
};
use haruspex_core::tools::{
    ToolDefinition, ToolExecContext, ToolMeta, ToolModeProfile, ToolOutput,
};
use serde_json::Value;

use crate::fs_tools::path::{refuse_if_exists, resolve_in_workdir, workdir_path_for_write};

/// What the media tools run on: the app's folders, task registries,
/// sidecars and engines. The app builds one from its handle; a server
/// builds its own.
#[derive(Clone)]
pub struct MediaHost {
    /// The app's data folder, or why there is none: where the sidecars'
    /// models are.
    pub data_dir: Result<PathBuf, String>,
    /// The data folder of the user this host works for, where their caches
    /// and voices are; none for the instance's own, whose is `data_dir`.
    pub user_dir: Option<PathBuf>,
    /// Where a window hears that Settings changed.
    pub events: Option<EventBus>,
    /// The background task registry, when there is one.
    pub tasks: Option<crate::tasks::BackgroundTasks>,
    /// Renders and other video tasks.
    pub video_tasks: Option<crate::video::tasks::VideoTasks>,
    pub sidecars: crate::sidecar_util::SidecarHost,
    /// The bundled Kokoro.
    pub koko: std::sync::Arc<crate::tts::KokoServer>,
    /// Whisper for the video tools and saved voices.
    pub transcriber: crate::video::transcribe::Transcriber,
    /// The bundled image engine.
    pub engine: std::sync::Arc<dyn image_local::LocalEngine>,
}

impl MediaHost {
    /// This host as `user` uses it: the background tasks it starts are
    /// theirs, and what it keeps goes in their folder (`paths`; none keeps the
    /// instance's).
    pub fn for_user(&self, user: Option<&str>, paths: Option<&UserPaths>) -> MediaHost {
        MediaHost {
            tasks: self.tasks.as_ref().map(|t| t.for_user(user)),
            user_dir: paths.map(|p| p.root.clone()),
            ..self.clone()
        }
    }

    /// This host for the user whose turn `ctx` is.
    pub fn for_turn(&self, ctx: &ToolExecContext) -> MediaHost {
        self.for_user(ctx.user_id(), ctx.user_paths.as_ref())
    }

    /// This host for `scope`'s user.
    pub fn for_scope(&self, scope: &haruspex_core::scope::UserScope) -> MediaHost {
        self.for_user(scope.user_id(), Some(&scope.paths))
    }

    fn data(&self) -> Result<&std::path::Path, String> {
        self.data_dir.as_deref().map_err(Clone::clone)
    }

    /// The data folder of the user this host works for.
    pub fn user_data(&self) -> Result<&std::path::Path, String> {
        match &self.user_dir {
            Some(dir) => Ok(dir),
            None => self.data(),
        }
    }

    /// The user's picture cache.
    pub fn image_dir(&self) -> Result<PathBuf, String> {
        crate::image_cache::cache_dir_in(self.user_data()?)
    }

    /// The user's sound cache.
    pub fn audio_dir(&self) -> Result<PathBuf, String> {
        crate::audio_cache::cache_dir_in(self.user_data()?)
    }

    /// The user's saved voices.
    pub fn voices_root(&self) -> Result<PathBuf, String> {
        self.user_data().map(crate::voices::voices_dir_in)
    }
}

/// The generation tools the host runs when no window is there to.
#[derive(Clone)]
pub struct HeadlessMedia {
    host: MediaHost,
    db: InstanceDb,
}

/// [`HeadlessMedia`] for one call: what it makes, and the cached pictures and
/// sounds it reads, are in `user`'s tables (the user whose turn it is).
#[derive(Clone)]
pub struct TurnMedia {
    host: MediaHost,
    /// Settings.
    db: InstanceDb,
    user: UserDb,
}

/// The tables of the user whose turn this is: what a media tool reads from
/// or keeps in the caches is theirs.
pub fn user_of(ctx: &ToolExecContext) -> Result<UserDb, String> {
    ctx.user_db
        .clone()
        .ok_or_else(|| "Media can be made only in a user's turn.".to_string())
}

/// Settings → Video editing's ffmpeg, ffprobe and melt.
pub fn video_binary_overrides(ctx: &ToolExecContext) -> crate::video::binaries::BinaryOverrides {
    let Some(db) = ctx.db.as_ref() else {
        return Default::default();
    };
    let val = haruspex_core::settings::get_section_value(
        db,
        haruspex_core::settings::SettingsSection::Media,
    )
    .ok()
    .flatten();
    let get = |k: &str| {
        val.as_ref()
            .and_then(|v| v.get(k))
            .and_then(|s| s.as_str())
            .map(str::trim)
            .unwrap_or("")
            .to_string()
    };
    crate::video::binaries::BinaryOverrides {
        ffmpeg: get("videoFfmpegPath"),
        ffprobe: get("videoFfprobePath"),
        melt: get("videoMeltPath"),
        ..Default::default()
    }
}

/// What Settings says about each kind of media, as far as running it here goes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaSetup {
    /// The backends of the music models that are on in Settings → Music
    /// generation (`musicModels`).
    pub music_backends: Vec<String>,
    /// Sound models are on in Settings → Sound effects (`soundModels`).
    pub sound: bool,
    /// Whether a 3D model maker is on, and whether a rigging model is.
    pub model_3d: bool,
    pub rig: bool,
    /// The backends of the image models that are on in Settings → Image
    /// generation (`imageModels`).
    pub image_backends: Vec<String>,
    /// The backends of the video models that are on in Settings → Video
    /// generation (`videoModels`).
    pub video_backends: Vec<String>,
    /// The most pictures one edit combines on an image model that runs
    /// here; 0 when none edits (`maxEditPictures`).
    pub edit_pictures: u32,
    /// An image upscaler is on, or an image model here that may upscale
    /// (`anyEntryCan('upscale')`).
    pub upscale: bool,
    /// A video upscaler is on in Settings → Video generation → Upscalers.
    pub video_upscale: bool,
}

impl MediaSetup {
    /// The tools Rust can run with this setup. Speech always: Kokoro is in
    /// the app, and a speech server that is not set up says so when asked.
    pub fn tools(&self) -> Vec<&'static str> {
        let mut tools = vec!["generate_speech"];
        if self
            .music_backends
            .iter()
            .any(|b| music_models::runs_here(b))
        {
            tools.push("generate_music");
        }
        if self.sound {
            tools.push("generate_sound");
        }
        if self.model_3d {
            tools.push(GENERATE_3D_MODEL);
        }
        if self.rig {
            tools.push(RIG_3D_MODEL);
        }
        if self.image_backends.iter().any(|b| image::runs_here(b)) {
            tools.extend(["generate_image", MAKE_ASSET_TOOL]);
            if self.edit_pictures > 0 {
                tools.push("edit_image");
            }
        }
        if self.upscale {
            tools.push("upscale_image");
        }
        if self.video_backends.iter().any(|b| video::runs_here(b)) {
            tools.push("generate_video");
        }
        if self.video_upscale {
            tools.push("upscale_video");
        }
        tools
    }
}

impl HeadlessMedia {
    pub fn new(host: MediaHost, db: InstanceDb) -> Self {
        Self { host, db }
    }

    fn setup(&self) -> MediaSetup {
        let (model_3d, rig) = model_3d::on(&self.db);
        MediaSetup {
            model_3d,
            rig,
            music_backends: music_models::backends_on(&self.db),
            sound: !sound::entries_on(&self.db).is_empty(),
            image_backends: image::backends_on(&self.db),
            video_backends: video::backends_on(&self.db),
            edit_pictures: image_edit::max_edit_pictures(&image::read_entries(
                setting(&self.db, "imageModels").as_ref(),
            )),
            upscale: image_upscale::can_upscale(&self.db),
            video_upscale: video_upscale::can_upscale(&self.db),
        }
    }

    /// The generation tools Rust can run now.
    pub fn tools(&self) -> Vec<&'static str> {
        self.setup().tools()
    }

    /// Their schemas: the same ones the window answers to.
    pub fn definitions(&self) -> Vec<(ToolDefinition, ToolMeta)> {
        let setup = self.setup();
        setup
            .tools()
            .into_iter()
            .filter_map(|name| match name {
                MAKE_ASSET_TOOL => Some(make_asset_tool()),
                GENERATE_3D_MODEL => Some(generate_definition()),
                RIG_3D_MODEL => Some(rig_definition()),
                _ => generation_tool(name),
            })
            .map(|(mut definition, meta)| {
                if meta.name == "edit_image" {
                    fit_also(&mut definition.function.parameters, setup.edit_pictures);
                }
                (definition, meta)
            })
            .collect()
    }

    /// Run `name` here, or `None` to leave it to the window: when it is not
    /// one of [`Self::tools`], and whenever a window is attached, which makes
    /// it with its progress card and asks before it replaces a file.
    pub async fn execute(
        &self,
        name: &str,
        args: &Value,
        ctx: &ToolExecContext,
    ) -> Option<ToolOutput> {
        if !self.tools().contains(&name) {
            return None;
        }
        if ctx.external.as_ref().is_some_and(|ext| ext.supports(name)) {
            return None;
        }
        let media = match user_of(ctx) {
            Ok(user) => &TurnMedia {
                host: self.host.for_turn(ctx),
                db: self.db.clone(),
                user,
            },
            Err(e) => return Some(failed(e)),
        };
        Some(match name {
            "generate_speech" => speech::run(media, args, ctx).await,
            "generate_music" => music::run(media, args, ctx).await,
            "generate_sound" => sound::run(media, args, ctx).await,
            GENERATE_3D_MODEL => model_3d::generate(media, args, ctx).await,
            RIG_3D_MODEL => model_3d::rig(media, args, ctx).await,
            "generate_image" => image::run(media, args, ctx).await,
            "edit_image" => image_edit::run(media, args, ctx).await,
            MAKE_ASSET_TOOL => make_asset::run(media, args, ctx).await,
            "upscale_image" => image_upscale::run(media, args, ctx).await,
            "upscale_video" => video_upscale::run(media, args, ctx).await,
            "generate_video" => video::run(media, args, ctx).await,
            _ => return None,
        })
    }
}

/// One top-level setting, from the section it is saved in.
pub fn setting(db: &InstanceDb, key: &str) -> Option<Value> {
    get_section_value(db, section_for_app_key(key))
        .ok()
        .flatten()
        .and_then(|section| section.get(key).cloned())
}

/// Keep what a probe said entry `id` of the `key` list can do
/// (`entryStore.saveCaps`): its `caps`, and `capsAt` for when. Nothing is
/// written when `same` says the kept caps already are these, or no entry has
/// that id. A window that is open hears of it through `events`, and reads the
/// section again.
pub fn save_caps(
    db: &InstanceDb,
    events: Option<&EventBus>,
    (key, id): (&str, &str),
    caps: Value,
    same: impl Fn(&Value) -> bool,
) {
    let section = section_for_app_key(key);
    let mut saved = match get_section_value(db, section) {
        Ok(Some(Value::Object(saved))) => saved,
        Ok(_) => return,
        Err(e) => {
            log::warn!("could not read {key} to keep what a model can do: {e}");
            return;
        }
    };
    let Some(entry) = saved
        .get_mut(key)
        .and_then(Value::as_array_mut)
        .and_then(|list| {
            list.iter_mut()
                .find(|e| e.get("id").and_then(Value::as_str) == Some(id))
        })
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    if entry.get("caps").is_some_and(&same) {
        return;
    }
    entry.insert("caps".to_string(), caps);
    entry.insert("capsAt".to_string(), Value::from(now_ms()));
    if let Err(e) = put_section_value(db, section, &Value::Object(saved)) {
        log::warn!("could not keep what a model can do in {key}: {e}");
        return;
    }
    if let Some(events) = events {
        events.publish(CoreEvent::SettingsChanged {
            section: section.as_str().to_string(),
            by: None,
        });
    }
}

/// A text setting, trimmed; empty when it was never saved.
pub fn text_setting(db: &InstanceDb, key: &str) -> String {
    setting(db, key)
        .as_ref()
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// The value of the API key Settings → API keys holds under `id`: kept in the
/// settings on a computer with no secret store, else under `apikey:<id>`.
pub async fn api_key(db: &InstanceDb, id: &str) -> Option<String> {
    let id = id.trim();
    if id.is_empty() {
        return None;
    }
    let keys = setting(db, "apiKeys")?;
    let entry = keys
        .as_array()?
        .iter()
        .find(|k| k.get("id").and_then(Value::as_str) == Some(id))?;
    let inline = entry.get("value").and_then(Value::as_str).unwrap_or("");
    if !inline.is_empty() {
        return Some(inline.to_string());
    }
    if entry.get("stored").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    crate::secrets::get(&format!("apikey:{id}"))
        .await
        .ok()
        .flatten()
        .filter(|v| !v.is_empty())
}

/// The chat or Code session a turn's audio is kept for, as
/// `(conversation, code session)`: the cache keeps a file as long as its
/// owner lasts.
pub fn owner_of(ctx: &ToolExecContext) -> (Option<String>, Option<String>) {
    match ctx.profile {
        ToolModeProfile::Code => (None, Some(ctx.session_id.clone())),
        ToolModeProfile::Chat | ToolModeProfile::Guest => (Some(ctx.session_id.clone()), None),
        ToolModeProfile::Shell | ToolModeProfile::Job => (None, None),
    }
}

/// The URL of a cached file, in the form this computer's pages use
/// (`customSchemeBase` in `src/lib/utils/mediaUrl.ts`).
pub fn cache_url(scheme: &str, hash: &str) -> String {
    if cfg!(any(windows, target_os = "android")) {
        format!("http://{scheme}.localhost/{hash}")
    } else {
        format!("{scheme}://localhost/{hash}")
    }
}

/// A tool's failure, as the model reads it.
pub fn failed(message: impl std::fmt::Display) -> ToolOutput {
    ToolOutput::err(format!("Error: {message}"))
}

/// Where a `path` argument saves, settled before anything is made, so a bad
/// path costs no minutes of work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveTarget {
    pub workdir: String,
    /// As the model gave it.
    pub path: String,
    pub overwrite: bool,
}

/// Settle where `path` saves in the turn's working folder. Nobody is there to
/// ask about a file that exists, so one is replaced only with `overwrite`.
pub fn prepare_save(
    ctx: &ToolExecContext,
    path: &str,
    overwrite: bool,
) -> Result<SaveTarget, String> {
    let Some(workdir) = ctx.workdir.as_ref() else {
        return Err(
            "There is no folder to save into. Leave out path to make it without saving it, and \
             it shows here; in Chat, the user picks a folder with the folder button."
                .into(),
        );
    };
    let workdir = workdir.to_string_lossy().into_owned();
    let root: PathBuf = workdir_path_for_write(&workdir)?;
    let resolved = resolve_in_workdir(&root, path)?;
    refuse_if_exists(&resolved, Some(overwrite), path)?;
    Ok(SaveTarget {
        workdir,
        path: path.to_string(),
        overwrite,
    })
}

/// Copy cached audio to a settled target; the answer's line saying how it went.
pub async fn save_cached_audio(media: &TurnMedia, target: &SaveTarget, hash: &str) -> String {
    let written = match media.host.audio_dir() {
        Ok(dir) => save_audio_in(&media.user, &dir, target, hash).await,
        Err(e) => Err(e),
    };
    saved_line(target, written)
}

/// Copy cached audio from the cache in `dir` to a settled target.
pub async fn save_audio_in(
    db: &UserDb,
    dir: &std::path::Path,
    target: &SaveTarget,
    hash: &str,
) -> Result<(), String> {
    let overwrite = Some(target.overwrite);
    crate::media_files::save_cached_audio_in(
        db,
        dir,
        hash,
        &target.workdir,
        &target.path,
        overwrite,
    )
    .await
}

/// Copy a cached picture from the cache in `dir` to a settled target.
pub async fn save_image_in(
    db: &UserDb,
    dir: &std::path::Path,
    target: &SaveTarget,
    hash: &str,
) -> Result<(), String> {
    let overwrite = Some(target.overwrite);
    crate::media_files::save_cached_image_in(
        db,
        dir,
        hash,
        &target.workdir,
        &target.path,
        overwrite,
    )
    .await
}

/// The answer's line saying how a save went (`savedLineOf`).
pub fn saved_line(target: &SaveTarget, written: Result<(), String>) -> String {
    match written {
        Ok(()) => format!("Wrote {}.", target.path),
        Err(e) => format!(
            "It is in the chat, but Could not write {}: {e}",
            target.path
        ),
    }
}

/// `value` as trimmed text; empty for anything that is not a string.
/// `edit_image`'s `also`, as many as the ablest model takes beside the
/// picture (`liveSchema`): gone when that is one.
fn fit_also(parameters: &mut Value, most: u32) {
    let Some(properties) = parameters
        .get_mut("properties")
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    if most <= 1 {
        properties.remove("also");
    } else if let Some(also) = properties.get_mut("also") {
        also["maxItems"] = Value::from(most - 1);
        also["description"] = Value::from(format!(
            "Up to {} more pictures to combine with it, named the same way.",
            most - 1
        ));
    }
}

/// A picture a call names (`_imageSource.ts`'s `read`): one the user
/// attached to the message ("attached", "attached:2"), a `haruspex-img:` URL
/// from the image cache, or an image file in the working folder.
pub struct NamedPicture {
    /// Its file name, for a form or a graph.
    pub name: String,
    pub bytes: Vec<u8>,
    /// Its image-cache hash, when it came from there.
    pub cached: Option<String>,
    pub width: u32,
    pub height: u32,
    pub format: Option<::image::ImageFormat>,
}

/// The picture `reference` names, read and measured; or why it can't be.
/// `what` names it in a sentence ("image", "also[0]").
pub fn read_picture(
    reference: &str,
    what: &str,
    ctx: &ToolExecContext,
    db: &crate::db::UserDb,
    image_dir: &std::path::Path,
) -> Result<NamedPicture, String> {
    let reference = reference.trim();
    if reference.is_empty() {
        return Err(format!("{what} is empty."));
    }
    let lower = reference.to_lowercase();
    let (name, bytes, cached) = if let Some(n) = attached_number(&lower) {
        read_attached(n, what, &ctx.user_images, db, image_dir)?
    } else if let Some(hash) = crate::image_cache::hash_from_url(reference) {
        let bytes = crate::image_cache::store::read_cached(db, image_dir, &hash)
            .map_err(|_| format!("{what} is no longer in the image cache."))?;
        ("image.png".to_string(), bytes, Some(hash))
    } else {
        let scheme = reference.split_once(':').is_some_and(|(s, _)| {
            s.len() > 1
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
        });
        if scheme {
            return Err(format!(
                "{what} must be \"attached\", a haruspex-img:// URL from this conversation, or a file in the working folder."
            ));
        }
        let Some(workdir) = ctx.workdir.as_ref() else {
            return Err(format!(
                "{what} is a path, but there is no working folder. In Chat, the user picks one with the folder button."
            ));
        };
        let ext = lower.rsplit('.').next().unwrap_or("");
        if !["png", "jpg", "jpeg", "webp"].contains(&ext) || !lower.contains('.') {
            return Err(format!("{what} must be a .png, .jpg or .webp file."));
        }
        let read = resolve_in_workdir(workdir, reference)
            .and_then(|file| std::fs::read(file).map_err(|e| e.to_string()))
            .map_err(|e| format!("Could not read {reference}: {e}"))?;
        let name = reference
            .rsplit(['/', '\\'])
            .next()
            .filter(|n| !n.is_empty())
            .unwrap_or("image.png")
            .to_string();
        (name, read, None)
    };
    let reader = ::image::ImageReader::new(std::io::Cursor::new(&bytes))
        .with_guessed_format()
        .ok();
    let format = reader.as_ref().and_then(|r| r.format());
    let Some((width, height)) = reader.and_then(|r| r.into_dimensions().ok()) else {
        return Err(format!("{what} could not be read as a picture."));
    };
    Ok(NamedPicture {
        name,
        bytes,
        cached,
        width,
        height,
        format,
    })
}

/// `attached` (1) or `attached:N`, as the window's `ATTACHED` reads it.
fn attached_number(lower: &str) -> Option<usize> {
    let rest = lower.strip_prefix("attached")?;
    if rest.is_empty() {
        return Some(1);
    }
    let digits = rest.strip_prefix(':')?;
    if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(digits.parse().unwrap_or(0))
}

/// The bytes of a picture the message carries: a data URL, or a picture of
/// the image cache by its `haruspex-img:` URL.
fn attached_bytes(
    url: &str,
    db: &crate::db::UserDb,
    image_dir: &std::path::Path,
) -> Option<(Vec<u8>, Option<String>)> {
    if let Some(hash) = crate::image_cache::hash_from_url(url) {
        let bytes = crate::image_cache::store::read_cached(db, image_dir, &hash).ok()?;
        return Some((bytes, Some(hash)));
    }
    let (head, data) = url.strip_prefix("data:")?.split_once(',')?;
    if !head.ends_with(";base64") {
        return None;
    }
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.trim())
        .ok()?;
    Some((bytes, None))
}

/// The user's `n`th attached picture (`readAttached`), as name, bytes and
/// cache hash; or why not.
fn read_attached(
    n: usize,
    what: &str,
    urls: &[String],
    db: &UserDb,
    image_dir: &std::path::Path,
) -> Result<(String, Vec<u8>, Option<String>), String> {
    if urls.is_empty() {
        return Err(format!("{what}: the user hasn't attached a picture."));
    }
    let found = (1..=urls.len())
        .contains(&n)
        .then(|| attached_bytes(&urls[n - 1], db, image_dir))
        .flatten();
    let Some((bytes, cached)) = found else {
        let count = urls.len();
        return Err(format!(
            "{what}: there are {count} attached pictures; use attached:1 to attached:{count}."
        ));
    };
    Ok((format!("attached-{n}.png"), bytes, cached))
}

pub fn trimmed(value: Option<&Value>) -> &str {
    value.and_then(Value::as_str).map_or("", str::trim)
}

/// A seed for a picture, a clip or a song, as the window draws one: a
/// random 31-bit number, so every backend takes it.
pub fn random_seed() -> u64 {
    u64::from(uuid::Uuid::new_v4().as_u128() as u32 >> 1)
}

/// One model saved in Settings (an entry of `imageModels`, `videoModels`,
/// `musicModels` or `soundModels`), read the same way for each kind.
#[derive(Clone, Copy)]
pub struct SavedEntry<'a>(pub &'a Value);

impl<'a> SavedEntry<'a> {
    /// The trimmed text under `key`, or empty.
    pub fn text(self, key: &str) -> String {
        trimmed(self.0.get(key)).to_string()
    }

    /// Whether the user turned it off.
    pub fn disabled(self) -> bool {
        self.0.get("disabled").and_then(Value::as_bool) == Some(true)
    }

    /// Its saved `caps`, when they are an object.
    pub fn caps(self) -> Option<&'a Value> {
        self.0.get("caps").filter(|caps| caps.is_object())
    }

    /// Its saved `options`, or null.
    pub fn options(self) -> &'a Value {
        self.0.get("options").unwrap_or(&Value::Null)
    }
}

/// The models saved in one setting, in order; none when it isn't a list.
pub fn saved_entries(saved: Option<&Value>) -> impl Iterator<Item = SavedEntry<'_>> {
    saved
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(SavedEntry)
}

/// `1 min 5 s`, or `42 s` under a minute.
pub fn minutes_and_seconds(seconds: f64) -> String {
    let s = seconds.round() as u64;
    if s < 60 {
        format!("{s} s")
    } else {
        format!("{} min {} s", s / 60, s % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speech_runs_everywhere_and_music_on_a_toolchest_or_ace_server() {
        assert_eq!(MediaSetup::default().tools(), ["generate_speech"]);
        let toolchest = MediaSetup {
            music_backends: vec!["llama-toolchest".into()],
            ..MediaSetup::default()
        };
        assert_eq!(toolchest.tools(), ["generate_speech", "generate_music"]);
        let ace = MediaSetup {
            music_backends: vec!["ace-server".into()],
            ..MediaSetup::default()
        };
        assert_eq!(ace.tools(), ["generate_speech", "generate_music"]);
        let unknown = MediaSetup {
            music_backends: vec!["something-new".into()],
            ..MediaSetup::default()
        };
        assert_eq!(unknown.tools(), ["generate_speech"]);
    }

    #[test]
    fn sound_effects_run_here_whenever_a_sound_model_is_on() {
        let setup = MediaSetup {
            sound: true,
            ..MediaSetup::default()
        };
        assert_eq!(setup.tools(), ["generate_speech", "generate_sound"]);
        assert!(generation_tool("generate_sound").is_some());
    }

    #[test]
    fn each_3d_tool_runs_here_while_a_model_of_its_kind_is_on() {
        let with = |model_3d: bool, rig: bool| MediaSetup {
            model_3d,
            rig,
            ..MediaSetup::default()
        };
        assert_eq!(
            with(true, false).tools(),
            ["generate_speech", "generate_3d_model"]
        );
        assert_eq!(
            with(true, true).tools(),
            ["generate_speech", "generate_3d_model", "rig_3d_model"]
        );
    }

    #[test]
    fn pictures_are_drawn_here_when_one_image_model_is_on_a_server_rust_speaks_to() {
        let with = |backends: &[&str]| MediaSetup {
            image_backends: backends.iter().map(|b| b.to_string()).collect(),
            ..MediaSetup::default()
        };
        assert_eq!(with(&[]).tools(), ["generate_speech"]);
        assert_eq!(with(&["something-new"]).tools(), ["generate_speech"]);
        for backend in ["comfyui", "lemonade", "local", "openrouter"] {
            assert_eq!(
                with(&[backend]).tools(),
                ["generate_speech", "generate_image", "make_asset"],
                "{backend}"
            );
        }
    }

    #[test]
    fn pictures_are_changed_here_when_a_model_here_can_edit() {
        let setup = |edit_pictures: u32| MediaSetup {
            image_backends: vec!["comfyui".into()],
            edit_pictures,
            ..MediaSetup::default()
        };
        assert_eq!(
            setup(0).tools(),
            ["generate_speech", "generate_image", "make_asset"]
        );
        assert_eq!(
            setup(3).tools(),
            [
                "generate_speech",
                "generate_image",
                "make_asset",
                "edit_image"
            ]
        );
        let (definition, _) = generation_tool("edit_image").unwrap();
        let mut three = definition.function.parameters.clone();
        fit_also(&mut three, 3);
        assert_eq!(three["properties"]["also"]["maxItems"], 2);
        let mut one = definition.function.parameters;
        fit_also(&mut one, 1);
        assert!(one["properties"].get("also").is_none());
    }

    #[test]
    fn pictures_are_upscaled_here_when_an_upscaler_or_a_model_here_can() {
        let setup = MediaSetup {
            upscale: true,
            ..MediaSetup::default()
        };
        assert_eq!(setup.tools(), ["generate_speech", "upscale_image"]);
        assert!(generation_tool("upscale_image").is_some());
    }

    #[test]
    fn clips_are_upscaled_here_when_a_video_upscaler_is_on() {
        let setup = MediaSetup {
            video_upscale: true,
            ..MediaSetup::default()
        };
        assert_eq!(setup.tools(), ["generate_speech", "upscale_video"]);
        assert!(generation_tool("upscale_video").is_some());
    }

    #[test]
    fn clips_are_made_here_only_on_a_server_rust_speaks_to() {
        let with = |backends: &[&str]| MediaSetup {
            video_backends: backends.iter().map(|b| b.to_string()).collect(),
            ..MediaSetup::default()
        };
        assert_eq!(with(&[]).tools(), ["generate_speech"]);
        assert_eq!(with(&["something-new"]).tools(), ["generate_speech"]);
        assert_eq!(
            with(&["openrouter"]).tools(),
            ["generate_speech", "generate_video"]
        );
        assert_eq!(
            with(&["comfyui", "llama-toolchest"]).tools(),
            ["generate_speech", "generate_video"]
        );
    }

    #[test]
    fn a_cached_file_has_this_computers_url() {
        let url = cache_url("haruspex-audio", "abc");
        if cfg!(windows) {
            assert_eq!(url, "http://haruspex-audio.localhost/abc");
        } else {
            assert_eq!(url, "haruspex-audio://localhost/abc");
        }
    }

    #[test]
    fn attached_names_the_users_pictures_in_order() {
        assert_eq!(attached_number("attached"), Some(1));
        assert_eq!(attached_number("attached:2"), Some(2));
        assert_eq!(attached_number("attached:0"), Some(0));
        assert_eq!(attached_number("attached:x"), None);
        assert_eq!(attached_number("attachedfile.png"), None);

        let db = InstanceDb::open_in_memory();
        let dir = tempfile::tempdir().unwrap();
        let png = |n: u8| {
            format!("data:image/png;base64,{}", {
                use base64::Engine;
                base64::engine::general_purpose::STANDARD.encode([n, n])
            })
        };
        let urls = [png(1), png(2)];
        let (name, bytes, cached) =
            read_attached(2, "image", &urls, &db.user(), dir.path()).unwrap();
        assert_eq!(
            (name.as_str(), bytes, cached),
            ("attached-2.png", vec![2, 2], None)
        );
        assert_eq!(
            read_attached(3, "image", &urls, &db.user(), dir.path()).unwrap_err(),
            "image: there are 2 attached pictures; use attached:1 to attached:2."
        );
        assert_eq!(
            read_attached(1, "also[0]", &[], &db.user(), dir.path()).unwrap_err(),
            "also[0]: the user hasn't attached a picture."
        );
    }

    #[test]
    fn lengths_read_as_the_page_writes_them() {
        assert_eq!(minutes_and_seconds(4.4), "4 s");
        assert_eq!(minutes_and_seconds(59.6), "1 min 0 s");
        assert_eq!(minutes_and_seconds(125.0), "2 min 5 s");
    }
}
