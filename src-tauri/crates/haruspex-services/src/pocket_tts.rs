//! Kyutai's Pocket TTS, which speaks conversations: its server (port 3002,
//! on the processor alone), the voices it speaks in, and copies of saved
//! voices.
//!
//! The server starts for its first [`PocketLease`] and stops with the last
//! one, so it uses no memory otherwise. It speaks in every lease's voice: a
//! request names one with a web address, so [`VoiceFiles`] serves the files
//! in use to it on this computer.
//!
//! It never goes on the network. Its config names files that are here, and
//! its home folder, where it would keep what it fetches, is one of ours.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::extract;
use axum::http::StatusCode;
use axum::routing::get;
use futures_util::StreamExt;
use log::{info, warn, Level};
use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

use crate::hash_util::{hex, random_hex, sha256_bytes, sha256_file};
use crate::models::{
    pocket_dir, pocket_model_path, pocket_ready, pocket_tokenizer_path, preset_voice_path,
    ModelManager, PresetVoice, ProgressSink,
};
use crate::server_util::BoxFuture;
use crate::sidecar_process::{sidecar_command, spawn_sidecar, SidecarChild, SidecarEvent};
use crate::sidecar_util::{
    base_url, health_url, new_log_buffer, ports, start_sidecar, timing, with_library_paths,
    LogBuffer, SidecarHost, SidecarStart, SidecarStatus, LOOPBACK,
};
use crate::sync_util::LockExt;
use crate::tts::PcmDecoder;

const CONFIG: &str = include_str!("../resources/pocket/english.yaml");
/// The `serve` answer's WAV header, before its samples.
const WAV_HEADER: usize = 44;
/// It leaves words out of more tokens than 50 at once, and says that it is
/// done. It adds a full stop to what has none.
const MOST_TOKENS: usize = 48;
/// The longest wait for more of a sentence. The first of it comes after a
/// quarter of a second, or once another conversation's sentence is made.
const STALLED: Duration = Duration::from_secs(10);
/// The longest that copying a voice may take. It takes about 3 s.
const COPY_TIMEOUT: Duration = Duration::from_secs(120);
/// The copy of a saved voice, beside its `reference.wav`.
const COPY_FILE: &str = "pocket.safetensors";

/// Kyutai's model that can copy a voice, which they give to people who accept
/// their terms: `languages/english/model.safetensors` of kyutai/pocket-tts.
const CLONING_FILE: &str = "cloning.safetensors";
const CLONING_BYTES: u64 = 219_029_196;
const CLONING_SHA256: &str = "bc96b82436c5ec00d3118ef3b01bc3358423e1766ecae3dca0aeea84789e7d74";

/// Why this computer can't run Pocket TTS; nothing when it can. Upstream
/// builds it for x86-64-v3 (Intel Haswell, AMD Zen and later).
pub fn unavailable() -> Option<&'static str> {
    #[cfg(target_arch = "x86_64")]
    if !(std::is_x86_feature_detected!("avx2")
        && std::is_x86_feature_detected!("fma")
        && std::is_x86_feature_detected!("bmi2"))
    {
        return Some("This computer's processor has no AVX2, which this voice needs.");
    }
    None
}

/// Settings → Audio → Conversation voice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoiceChoice {
    /// The voice that reads answers aloud.
    Kokoro,
    Preset(PresetVoice),
    /// A copy of the saved voice with this id.
    Saved(String),
}

impl VoiceChoice {
    /// What `setting` names: `kokoro`, `pocket:<name>` or `saved:<id>`. A
    /// voice that is gone counts as the default one.
    pub fn of(setting: &str, voices_root: &Path) -> Self {
        let preset = Self::Preset(PresetVoice::default());
        match setting.split_once(':') {
            None if setting == "kokoro" => Self::Kokoro,
            Some(("pocket", name)) => PresetVoice::named(name).map_or(preset, Self::Preset),
            Some(("saved", id)) if copy_path(voices_root, id).is_ok_and(|p| p.is_file()) => {
                Self::Saved(id.to_string())
            }
            _ => preset,
        }
    }

    /// The voice's file for Pocket TTS; none for Kokoro.
    pub fn file(&self, models_dir: &Path, voices_root: &Path) -> Option<PathBuf> {
        match self {
            Self::Kokoro => None,
            Self::Preset(voice) => Some(preset_voice_path(models_dir, *voice)),
            Self::Saved(id) => copy_path(voices_root, id).ok(),
        }
    }
}

/// Where the copy of saved voice `id` is kept.
pub fn copy_path(voices_root: &Path, id: &str) -> Result<PathBuf, String> {
    Ok(crate::voices::voice_dir(voices_root, id)?.join(COPY_FILE))
}

/// What Settings → Audio → Conversation voice can offer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct PocketStatus {
    /// Why this computer can't run Pocket TTS, when it can't.
    pub unavailable: Option<String>,
    /// Kyutai's model that copies voices is here.
    pub can_copy: bool,
    /// The saved voices that have a copy, by id.
    pub copied: Vec<String>,
}

pub fn status(models_dir: &Path, voices_root: &Path) -> PocketStatus {
    let has_copy = |id: &String| copy_path(voices_root, id).is_ok_and(|p| p.is_file());
    PocketStatus {
        unavailable: unavailable().map(str::to_string),
        can_copy: pocket_dir(models_dir).join(CLONING_FILE).is_file(),
        copied: crate::voices::list(voices_root)
            .into_iter()
            .map(|voice| voice.id)
            .filter(has_copy)
            .collect(),
    }
}

/// Get what Pocket TTS needs to speak as `setting` says. False when Kokoro
/// is to speak: it is chosen, or this computer can't run Pocket TTS.
pub async fn download(
    models: &ModelManager,
    sink: ProgressSink<'_>,
    voices_root: &Path,
    setting: &str,
) -> Result<bool, String> {
    let preset = match VoiceChoice::of(setting, voices_root) {
        VoiceChoice::Kokoro => return Ok(false),
        _ if unavailable().is_some() => return Ok(false),
        VoiceChoice::Preset(voice) => Some(voice),
        VoiceChoice::Saved(_) => None,
    };
    pocket_ready(models, sink, preset).await?;
    Ok(true)
}

/// The config with its two files filled in, as YAML's quoted strings.
fn config(weights: &Path, tokenizer: &Path) -> String {
    let quoted = |path: &Path| serde_json::Value::from(path.to_string_lossy()).to_string();
    CONFIG
        .replace("{weights}", &quoted(weights))
        .replace("{tokenizer}", &quoted(tokenizer))
}

/// The voice files that leases speak with, by the name each is served under.
type InUse = Arc<std::sync::Mutex<HashMap<String, Vec<PathBuf>>>>;

/// Serves the voice files in use to Pocket TTS, on this computer only and
/// under a path that nobody else can know, until it is dropped.
struct VoiceFiles {
    url: String,
    task: JoinHandle<()>,
}

impl VoiceFiles {
    async fn serve(in_use: InUse) -> Result<Self, String> {
        let failed = |e: std::io::Error| format!("Couldn't serve the voice files: {e}");
        let listener = tokio::net::TcpListener::bind((LOOPBACK, 0))
            .await
            .map_err(failed)?;
        let port = listener.local_addr().map_err(failed)?.port();
        let secret = random_hex(16)?;
        let give = move |extract::Path(name): extract::Path<String>| {
            let path = in_use
                .lock_or_recover()
                .get(&name)
                .and_then(|paths| paths.first().cloned());
            async move {
                let path = path.ok_or(StatusCode::NOT_FOUND)?;
                tokio::fs::read(path)
                    .await
                    .map_err(|_| StatusCode::NOT_FOUND)
            }
        };
        let app = axum::Router::new().route(&format!("/{secret}/{{name}}"), get(give));
        let task = tokio::spawn(async move {
            if let Err(e) = axum::serve(listener, app).await {
                warn!("Pocket TTS's voice files are no longer served: {e}");
            }
        });
        Ok(Self {
            url: format!("{}/{secret}", base_url(port)),
            task,
        })
    }

    fn url_of(&self, name: &str) -> String {
        format!("{}/{name}", self.url)
    }
}

impl Drop for VoiceFiles {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// What a start of the server needs.
#[derive(Clone)]
struct Setup {
    sidecars: SidecarHost,
    /// Pocket TTS's own folder among the models.
    dir: PathBuf,
    weights: PathBuf,
    tokenizer: PathBuf,
    /// The server wants one voice at its start.
    voice: PathBuf,
}

impl Setup {
    /// The server's home folder. There is one server on this computer, so
    /// whatever is in it before a start was left by one that is gone.
    fn home(&self) -> PathBuf {
        self.dir.join("home")
    }
}

struct Started {
    url: String,
    status: Arc<Mutex<SidecarStatus>>,
    child: Option<SidecarChild>,
}

type Starter = Box<dyn Fn(Setup, LogBuffer) -> BoxFuture<Result<Started, String>> + Send + Sync>;

/// What every run of the program gets: no stray downloads through a proxy or
/// into the user's home folder, and an error for a sentence without an end.
fn environment(home: &Path) -> Vec<(&'static str, String)> {
    let home = home.to_string_lossy().into_owned();
    vec![
        ("HOME", home.clone()),
        ("USERPROFILE", home),
        ("NO_PROXY", LOOPBACK.into()),
        ("no_proxy", LOOPBACK.into()),
        // Else a sentence that it can't end is cut off without a word.
        ("KPOCKET_TTS_ERROR_WITHOUT_EOS", "1".into()),
        // glibc gives each of its threads (one per core) a pool of memory that
        // it doesn't give back: 1.2 GB after half an hour's talk, 0.5 GB with
        // two pools. Other systems ignore this.
        ("MALLOC_ARENA_MAX", "2".into()),
    ]
}

/// Make `home` new, with the config in it; the config's path.
fn fresh_home(home: &Path, config: &str) -> Result<PathBuf, String> {
    remove_home(home);
    let path = home.join("config.yaml");
    std::fs::create_dir_all(home)
        .and_then(|()| std::fs::write(&path, config))
        .map_err(|e| format!("Couldn't write Pocket TTS's config: {e}"))?;
    Ok(path)
}

fn remove_home(home: &Path) {
    match std::fs::remove_dir_all(home) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            warn!("Pocket TTS's home folder wasn't deleted: {e}");
        }
        _ => {}
    }
}

fn start_pocket(setup: Setup, log: LogBuffer) -> BoxFuture<Result<Started, String>> {
    Box::pin(async move {
        let home = setup.home();
        let config = fresh_home(&home, &config(&setup.weights, &setup.tokenizer))?;
        let text = |path: &Path| path.to_string_lossy().into_owned();
        let args = [
            "serve",
            "--host",
            LOOPBACK,
            "--port",
            &ports::POCKET.to_string(),
            "--quantize",
            "--config",
            &text(&config),
            "--default-voice",
            &text(&setup.voice),
        ];
        let spec = SidecarStart {
            name: "pocket-tts",
            id: "pocket-tts",
            port: ports::POCKET,
            args: args.map(str::to_string).to_vec(),
            env: environment(&home),
            ready_markers: &[],
            // It writes its whole log there, and warns at every sentence.
            stderr_level: Level::Debug,
            health_url: health_url(ports::POCKET),
            accept_any: false,
            health_timeout: timing::HEALTH_POLL_TIMEOUT,
        };
        let child = Mutex::new(None);
        // This start's own, so an earlier server's end can't fail it.
        let status = Arc::new(Mutex::new(SidecarStatus::Stopped));
        start_sidecar(&setup.sidecars, spec, &child, &status, &log).await?;
        Ok(Started {
            url: base_url(ports::POCKET),
            status,
            child: child.into_inner(),
        })
    })
}

struct Run {
    id: u64,
    started: Started,
    files: VoiceFiles,
    home: PathBuf,
}

/// A running server to ask, and which run of it this is.
struct Running {
    id: u64,
    url: String,
    voice_url: String,
}

struct Inner {
    /// Held while it starts or stops, so there is only ever one.
    run: Mutex<Option<Run>>,
    next_id: AtomicU64,
    closed: AtomicBool,
    in_use: InUse,
    client: reqwest::Client,
    log: LogBuffer,
    /// [`start_pocket`]; a test's stand-in.
    start: Starter,
}

/// Pocket TTS's server. Clones share it.
#[derive(Clone)]
pub struct PocketTts(Arc<Inner>);

impl Default for PocketTts {
    fn default() -> Self {
        Self::with(Box::new(start_pocket))
    }
}

impl PocketTts {
    pub fn new() -> Self {
        Self::default()
    }

    fn with(start: Starter) -> Self {
        let client = reqwest::Client::builder()
            .no_proxy()
            .read_timeout(STALLED)
            .build()
            .expect("reqwest::Client::builder");
        Self(Arc::new(Inner {
            run: Mutex::new(None),
            next_id: AtomicU64::new(1),
            closed: AtomicBool::new(false),
            in_use: InUse::default(),
            client,
            log: new_log_buffer(),
            start,
        }))
    }

    /// Start the server, unless it is up, and keep it up to speak in the
    /// voice that the file `voice` holds, until the lease is dropped.
    pub async fn lease(
        &self,
        sidecars: SidecarHost,
        models_dir: &Path,
        voice: &Path,
    ) -> Result<PocketLease, String> {
        let tokenizer = pocket_tokenizer_path(models_dir);
        let tokens = tokenizers::Tokenizer::from_file(&tokenizer)
            .map_err(|e| format!("its tokenizer can't be read: {e}"))?;
        let hash = sha256_file(voice, |_| {})
            .await
            .map_err(|e| format!("its voice can't be read: {e}"))?;
        let name = format!("{hash}.safetensors");
        self.0
            .in_use
            .lock_or_recover()
            .entry(name.clone())
            .or_default()
            .push(voice.to_path_buf());
        let lease = PocketLease {
            pocket: self.clone(),
            setup: Setup {
                sidecars,
                dir: pocket_dir(models_dir),
                weights: pocket_model_path(models_dir),
                tokenizer,
                voice: voice.to_path_buf(),
            },
            name,
            tokens,
            runtime: tokio::runtime::Handle::current(),
        };
        lease.running(None).await?;
        Ok(lease)
    }

    /// Whether anybody speaks in the voice that the file `voice` holds.
    fn speaks_in(&self, voice: &Path) -> bool {
        let in_use = self.0.in_use.lock_or_recover();
        in_use.values().flatten().any(|path| path == voice)
    }

    /// Delete saved voice `id` with its copy, unless a conversation speaks in
    /// it.
    pub fn delete_voice(&self, voices_root: &Path, id: &str) -> Result<(), String> {
        if self.speaks_in(&copy_path(voices_root, id)?) {
            return Err("A conversation is using this voice. Turn it off first.".into());
        }
        crate::voices::delete(voices_root, id)
    }

    /// Stop the server, whoever uses it. It never starts again: Haruspex is
    /// closing.
    pub async fn stop(&self) {
        self.0.closed.store(true, Ordering::SeqCst);
        stop_run(&mut *self.0.run.lock().await).await;
    }

    /// The server, started if it isn't up. `failed` is a run that didn't do
    /// its work: it is stopped first, unless somebody else already has.
    async fn running(
        &self,
        setup: &Setup,
        voice: &str,
        failed: Option<u64>,
    ) -> Result<Running, String> {
        let mut run = self.0.run.lock().await;
        if self.0.closed.load(Ordering::SeqCst) {
            return Err("Haruspex is closing".into());
        }
        // A sentence was asked for as its conversation ended. A server started
        // for it now would have nobody to stop it.
        if !self.0.in_use.lock_or_recover().contains_key(voice) {
            return Err("nobody uses it any more".into());
        }
        if let Some(r) = run.as_ref().filter(|r| failed != Some(r.id)) {
            if *r.started.status.lock().await == SidecarStatus::Ready {
                return Ok(r.running(voice));
            }
        }
        stop_run(&mut run).await;
        info!("Starting Pocket TTS for a conversation");
        let files = VoiceFiles::serve(Arc::clone(&self.0.in_use)).await?;
        let started = (self.0.start)(setup.clone(), self.0.log.clone()).await?;
        let status = Arc::clone(&started.status);
        let r = run.insert(Run {
            id: self.0.next_id.fetch_add(1, Ordering::SeqCst),
            started,
            files,
            home: setup.home(),
        });
        let running = r.running(voice);
        if let Err(e) = wait_ready(&status).await {
            stop_run(&mut run).await;
            return Err(e);
        }
        Ok(running)
    }

    /// Clear up after the last lease on the voice called `name`.
    async fn let_go(&self, name: &str) {
        let mut run = self.0.run.lock().await;
        // Looked at only now, since a new lease may have come.
        let (nobody, unused) = {
            let in_use = self.0.in_use.lock_or_recover();
            (in_use.is_empty(), !in_use.contains_key(name))
        };
        if nobody {
            stop_run(&mut run).await;
        } else if let Some(r) = run.as_ref().filter(|_| unused) {
            // What the server fetched. It names each file after its address.
            let fetched = sha256_bytes(r.files.url_of(name).as_bytes());
            let kept = r.home.join(".cache").join("pocket_tts");
            let _ = tokio::fs::remove_file(kept.join(format!("{fetched}.safetensors"))).await;
        }
    }
}

impl Run {
    fn running(&self, voice: &str) -> Running {
        Running {
            id: self.id,
            url: self.started.url.clone(),
            voice_url: self.files.url_of(voice),
        }
    }
}

/// Until a started server answers. The health watch gives up after 30 s.
async fn wait_ready(status: &Mutex<SidecarStatus>) -> Result<(), String> {
    loop {
        match status.lock().await.clone() {
            SidecarStatus::Ready => return Ok(()),
            SidecarStatus::Starting => {}
            SidecarStatus::Stopped => return Err("it was stopped".into()),
            SidecarStatus::Error(e) => return Err(e),
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn stop_run(run: &mut Option<Run>) {
    let Some(Run { started, home, .. }) = run.take() else {
        return;
    };
    // First, so its end isn't logged as a failure.
    *started.status.lock().await = SidecarStatus::Stopped;
    if let Some(Err(e)) = started.child.map(SidecarChild::kill) {
        warn!("Pocket TTS didn't stop: {e}");
    }
    remove_home(&home);
}

/// Takes the samples of a sentence as they are made.
pub type Samples<'a> = &'a mut (dyn FnMut(Vec<f32>) + Send);

/// Speaks in one voice, and keeps the server up for it.
pub struct PocketLease {
    pocket: PocketTts,
    setup: Setup,
    /// What the voice's file is served as.
    name: String,
    tokens: tokenizers::Tokenizer,
    /// A lease may be dropped on a thread with no runtime.
    runtime: tokio::runtime::Handle,
}

impl PocketLease {
    /// The run that failed has to be named, so that only it is stopped. On a
    /// task of its own: a start that nobody waits for any more must still be
    /// kept track of.
    async fn running(&self, failed: Option<u64>) -> Result<Running, String> {
        let (pocket, setup, name) = (self.pocket.clone(), self.setup.clone(), self.name.clone());
        self.runtime
            .spawn(async move { pocket.running(&setup, &name, failed).await })
            .await
            .map_err(|e| format!("it didn't start: {e}"))?
    }

    /// Whether Pocket TTS says all of `text` when it is asked for in one go.
    pub fn says_whole(&self, text: &str) -> bool {
        self.tokens
            .encode_fast(text, true)
            .is_ok_and(|tokens| tokens.len() <= MOST_TOKENS)
    }

    /// Speak `pieces` one after the other, 24 kHz mono, and give the sound to
    /// `on` as it is made. Each has to be one that it [says
    /// whole](Self::says_whole). The first time that the server fails, it is
    /// started again, `again` is called, and the piece is made again from its
    /// beginning. Dropping this stops the server's work on it.
    pub async fn speak(
        &self,
        pieces: &[String],
        on: Samples<'_>,
        again: impl Fn(),
    ) -> Result<(), String> {
        let mut tried = false;
        for piece in pieces {
            let mut failed = None;
            loop {
                let why = match self.running(failed).await {
                    Ok(running) => {
                        if failed.is_some() {
                            again();
                        }
                        failed = Some(running.id);
                        match self.ask(&running, piece, on).await {
                            Ok(()) => break,
                            Err(why) => why,
                        }
                    }
                    Err(why) => why,
                };
                if std::mem::replace(&mut tried, true) {
                    return Err(why);
                }
                warn!("Pocket TTS failed, starting it again: {why}");
            }
        }
        Ok(())
    }

    async fn ask(&self, running: &Running, text: &str, on: Samples<'_>) -> Result<(), String> {
        let form = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("text", text)
            .append_pair("voice_url", &running.voice_url)
            .finish();
        let gone = |e: reqwest::Error| e.without_url().to_string();
        let answer = self
            .pocket
            .0
            .client
            .post(format!("{}/tts", running.url))
            .header("content-type", "application/x-www-form-urlencoded")
            .body(form)
            .send()
            .await
            .map_err(gone)?;
        let status = answer.status();
        if !status.is_success() {
            let why: String = answer.text().await.map_err(gone)?;
            return Err(format!(
                "{status}: {}",
                why.chars().take(300).collect::<String>()
            ));
        }
        let mut body = answer.bytes_stream();
        let mut header = WAV_HEADER;
        let mut pcm = PcmDecoder::default();
        let mut silent = true;
        while let Some(bytes) = body.next().await {
            let bytes = bytes.map_err(gone)?;
            let skipped = header.min(bytes.len());
            header -= skipped;
            let samples = pcm.push(&bytes[skipped..]);
            if !samples.is_empty() {
                silent = false;
                on(samples);
            }
        }
        if silent {
            return Err("it said nothing".into());
        }
        Ok(())
    }
}

impl Drop for PocketLease {
    fn drop(&mut self) {
        {
            let mut in_use = self.pocket.0.in_use.lock_or_recover();
            let left = in_use.get_mut(&self.name).map(|paths| {
                if let Some(at) = paths.iter().position(|p| *p == self.setup.voice) {
                    paths.swap_remove(at);
                }
                paths.len()
            });
            if left == Some(0) {
                in_use.remove(&self.name);
            }
        }
        let (pocket, name) = (self.pocket.clone(), std::mem::take(&mut self.name));
        self.runtime
            .spawn(async move { pocket.let_go(&name).await });
    }
}

/// Keep `path` as the model that copies voices, once it has shown to be it.
pub async fn add_cloning_model(models_dir: &Path, path: &Path) -> Result<(), String> {
    add_checked(&pocket_dir(models_dir), path, CLONING_BYTES, CLONING_SHA256).await
}

async fn add_checked(dir: &Path, path: &Path, size: u64, sha256: &str) -> Result<(), String> {
    const WRONG: &str = "This isn't the file. Choose languages/english/model.safetensors, \
                         downloaded from huggingface.co/kyutai/pocket-tts.";
    let unread = |e: std::io::Error| format!("The file can't be read: {e}");
    let unkept = |e: std::io::Error| format!("The file can't be kept: {e}");
    let mut from = tokio::fs::File::open(path).await.map_err(unread)?;
    if from.metadata().await.map_err(unread)?.len() != size {
        return Err(WRONG.into());
    }
    tokio::fs::create_dir_all(dir).await.map_err(unkept)?;
    let part = dir.join(format!("{CLONING_FILE}.partial"));
    // What is checked is what was written, whatever happens to `path`.
    let copied = async {
        use sha2::{Digest, Sha256};
        let mut to = tokio::fs::File::create(&part).await.map_err(unkept)?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 1024 * 1024];
        loop {
            let n = from.read(&mut buf).await.map_err(unread)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            to.write_all(&buf[..n]).await.map_err(unkept)?;
        }
        to.flush().await.map_err(unkept)?;
        if hex(&hasher.finalize()) != sha256 {
            return Err(WRONG.to_string());
        }
        drop(to);
        tokio::fs::rename(&part, dir.join(CLONING_FILE))
            .await
            .map_err(unkept)
    }
    .await;
    if copied.is_err() {
        let _ = tokio::fs::remove_file(&part).await;
    }
    copied
}

/// Copy saved voice `id`, so that Pocket TTS can speak in it. Its owner's
/// consent, which every saved voice has, covers this.
pub async fn copy_voice(
    models: &ModelManager,
    sink: ProgressSink<'_>,
    sidecars: &SidecarHost,
    voices_root: &Path,
    id: &str,
) -> Result<(), String> {
    if let Some(why) = unavailable() {
        return Err(why.into());
    }
    if copy_path(voices_root, id)?.is_file() {
        return Ok(());
    }
    let models_dir = models.models_dir();
    let weights = pocket_dir(models_dir).join(CLONING_FILE);
    if !weights.is_file() {
        return Err("Copying a voice needs Kyutai's model for it.".into());
    }
    pocket_ready(models, sink, None).await?;
    let config = config(&weights, &pocket_tokenizer_path(models_dir));
    let mut program = sidecar_command("haruspex-pocket-tts")?;
    with_library_paths(&mut program, sidecars.resource_dir.as_deref());
    export_voice(program, sidecars, voices_root, id, &config).await
}

/// Run `program`'s `export-voice` on `id`'s recording.
async fn export_voice(
    mut program: Command,
    sidecars: &SidecarHost,
    voices_root: &Path,
    id: &str,
    config: &str,
) -> Result<(), String> {
    let voice_dir = crate::voices::voice_dir(voices_root, id)?;
    if !voice_dir.is_dir() {
        return Err(format!("No saved voice {id}."));
    }
    // Everything it writes goes in here first, so half a copy is never used.
    let work = voice_dir.join(format!(".pocket-{}", random_hex(4)?));
    let made = async {
        let config = fresh_home(&work, config)?;
        let out = work.join(COPY_FILE);
        program
            .arg("export-voice")
            .arg("--config")
            .arg(&config)
            .arg(crate::voices::reference_path(voices_root, id)?)
            .arg(&out)
            .envs(environment(&work));
        run_to_end(program, sidecars).await?;
        std::fs::rename(&out, copy_path(voices_root, id)?)
            .map_err(|e| format!("The voice wasn't copied: {e}"))
    }
    .await;
    remove_home(&work);
    made
}

/// Run `program` until it is done. An error holds the last it wrote.
async fn run_to_end(program: Command, sidecars: &SidecarHost) -> Result<(), String> {
    let (mut events, child) = spawn_sidecar(program, "pocket-tts-copy", sidecars.registry.clone())?;
    let mut last = String::new();
    let ended = tokio::time::timeout(COPY_TIMEOUT, async {
        while let Some(event) = events.recv().await {
            match event {
                SidecarEvent::Stderr(line) | SidecarEvent::Stdout(line) => {
                    let line = String::from_utf8_lossy(&line).trim().to_string();
                    log::debug!("pocket-tts: {line}");
                    if !line.is_empty() {
                        last = line;
                    }
                }
                SidecarEvent::Terminated { code: Some(0), .. } => return Ok(()),
                SidecarEvent::Terminated { .. } => break,
                SidecarEvent::Error(e) => last = e,
            }
        }
        Err(format!("The voice wasn't copied: {last}"))
    })
    .await;
    // Also takes it off the list of what runs.
    let _ = child.kill();
    ended.unwrap_or_else(|_| Err("Copying the voice took too long.".into()))
}

#[cfg(test)]
#[path = "pocket_tts_tests.rs"]
pub(crate) mod tests;
