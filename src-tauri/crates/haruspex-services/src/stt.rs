//! Speech to text for voice input. Cohere Transcribe 2 Nano hears, on a
//! llama-server of its own (port 8769, on the processor alone), unless
//! Settings → Audio → Speech model picks whisper large-v3-turbo.
//!
//! A server starts for its first [`SpeechLease`] and stops five minutes after
//! the last one is dropped. When Nano can't be downloaded or started, a whisper
//! model that is already on this computer hears instead, and what it hears
//! carries a notice that says so.
//!
//! Nano writes words for silence, and refuses more than about 30 s at once,
//! so it only ever gets the stretches somebody speaks in
//! ([`crate::voice::pieces`]).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use log::{info, warn, Level};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::models::{nano_files, nano_ready, ModelManager, NanoFiles, ProgressSink};
use crate::server::{api_key, cors_args, API_KEY_ENV, NO_PAGE_ORIGIN};
use crate::server_util::BoxFuture;
use crate::sidecar_process::SidecarChild;
use crate::sidecar_util::{
    base_url, clear_logs, health_url, http_client_with_bearer, new_log_buffer, ports,
    snapshot_logs, start_sidecar, timing, LogBuffer, SidecarHost, SidecarStart, SidecarStatus,
    LOOPBACK,
};
use crate::sync_util::LockExt;
use crate::video::transcribe::{language_for, Transcriber, WhisperLease};
use crate::voice::engine::Transcribe;
use crate::voice::pieces::pieces_with_voice;
use crate::whisper::{WhisperServer, WHISPER_VIDEO_MODEL};

/// A server stops this long after the last lease on it.
const IDLE_STOP: Duration = Duration::from_secs(300);
/// After Nano couldn't be had, whisper hears for this long before Nano is
/// tried again, so a computer that is offline doesn't wait at every phrase.
const TRY_AGAIN: Duration = Duration::from_secs(600);
/// The longest wait for one piece's words. They take a second at most.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);
/// Nano writes a word or two for a cough or a sneeze. For so few tokens it has
/// to be this much surer of them than of "no words". Of 424 such sounds, 142
/// gave words without this and 70 with it, when English was named. Of 180 short
/// phrases in 14 languages that it heard right, 7 were lost, and with no
/// language named 7 of 148.
const NEARLY: f32 = 8.0;
/// "Go, go, go, go!" and the token that ends it.
const FEW_TOKENS: usize = 9;
/// What Nano hears, and what every recording is resampled to.
const RATE: u32 = 16_000;

/// The languages Nano knows. Any other setting, "auto" among them, leaves it
/// to find out.
const NANO_LANGUAGES: [&str; 14] = [
    "ar", "zh", "nl", "en", "fr", "de", "el", "it", "ja", "ko", "pl", "pt", "es", "vi",
];

/// Settings → Audio → Speech model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub enum SpeechModel {
    #[default]
    #[serde(rename = "nano")]
    Nano,
    #[serde(rename = "large-v3-turbo")]
    LargeV3Turbo,
}

/// Where a recording comes from: whisper hears this computer's microphone on
/// voice input's own server, and a browser's on the video tools'. A browser's
/// conversation is heard as `Here`: only that server leaves silence alone, and
/// the video tools would wait for theirs until the conversation is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mic {
    Here,
    Browser,
}

/// What voice input wants to be heard with.
#[derive(Clone, Debug)]
pub struct Wants {
    pub model: SpeechModel,
    /// Settings → Audio → Spoken language: a code, or `auto`.
    pub language: String,
    pub mic: Mic,
}

impl Wants {
    /// The language to name to Nano, or none for it to find out.
    fn language(&self) -> Option<&'static str> {
        NANO_LANGUAGES.into_iter().find(|l| *l == self.language)
    }
}

/// What was said: "" for silence.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct Heard {
    pub text: String,
    /// Said by whisper in Nano's place, and why.
    pub notice: Option<String>,
}

/// What a lease starts servers and downloads models with.
pub struct SpeechHost<'a> {
    pub transcriber: &'a Transcriber,
    pub models: &'a ModelManager,
    pub progress: ProgressSink<'a>,
}

/// Why Nano didn't hear something.
enum Failed {
    /// It is gone, or doesn't answer.
    Gone(String),
    /// It answered that it won't.
    Refused(String),
}

/// Who uses a server now, so it can stop once nobody has for a while.
#[derive(Default)]
struct Uses {
    held: AtomicUsize,
    /// Grows with every lease taken and every stop planned, so a planned
    /// stop knows whether anything happened since.
    generation: AtomicU64,
}

impl Uses {
    fn idle_since(&self, generation: u64) -> bool {
        self.held.load(Ordering::SeqCst) == 0
            && self.generation.load(Ordering::SeqCst) == generation
    }
}

/// The servers voice input's log can come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Server {
    Nano,
    Whisper,
    /// The video tools' whisper, for a browser's recording.
    Video,
}

/// A started Nano: where it answers, how it is doing, and its process.
struct Started {
    url: String,
    status: Arc<Mutex<SidecarStatus>>,
    child: Option<SidecarChild>,
}

struct Run {
    id: u64,
    started: Started,
    client: reqwest::Client,
}

/// A running Nano to ask, and which run of it this is.
#[derive(Clone)]
struct Running {
    id: u64,
    url: String,
    client: reqwest::Client,
}

type Starter = Box<
    dyn Fn(SidecarHost, NanoFiles, LogBuffer) -> BoxFuture<Result<Started, String>> + Send + Sync,
>;

/// The llama-server that runs Nano. Apart from the chat model's
/// ([`crate::server::LlamaServer`]), whose settings and restarts don't
/// concern it.
struct NanoServer {
    /// Held while it starts or stops, so there is only ever one.
    run: Mutex<Option<Run>>,
    next_id: AtomicU64,
    uses: Uses,
    log: LogBuffer,
    /// [`start_nano`]; a test's stand-in.
    start: Starter,
}

/// Nano's llama-server arguments: never the GPU, which it doesn't need and
/// the chat model does.
fn nano_args(files: &NanoFiles, threads: usize) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "-m".into(),
        files.model.to_string_lossy().into_owned(),
        "--mmproj".into(),
        files.mmproj.to_string_lossy().into_owned(),
        "--host".into(),
        LOOPBACK.into(),
        "--port".into(),
        ports::NANO.to_string(),
        "--device".into(),
        "none".into(),
        "-t".into(),
        threads.to_string(),
        "-c".into(),
        "2048".into(),
        "--parallel".into(),
        "1".into(),
    ];
    args.extend(cors_args(Some(NO_PAGE_ORIGIN)));
    args
}

/// Half the computer's physical cores, at most 3. They wait for each other all
/// the time, so on a busy computer each more makes it slower: with 8 other
/// programs at work on 8 cores, a phrase of 2 s took 0.3 s with 3 threads and
/// over 9 s with 8. With nothing else at work, 3 are 50 ms slower than 8.
fn threads() -> usize {
    let cores = sysinfo::System::physical_core_count()
        .ok()
        .or_else(|| std::thread::available_parallelism().ok().map(Into::into))
        .unwrap_or(4);
    (cores / 2).clamp(1, 3)
}

fn start_nano(
    host: SidecarHost,
    files: NanoFiles,
    log: LogBuffer,
) -> BoxFuture<Result<Started, String>> {
    Box::pin(async move {
        let spec = SidecarStart {
            name: "llama-server",
            id: "nano-server",
            port: ports::NANO,
            args: nano_args(&files, threads()),
            env: vec![(API_KEY_ENV, api_key().to_string())],
            ready_markers: &[],
            // It writes its whole log there, not only errors.
            stderr_level: Level::Info,
            health_url: health_url(ports::NANO),
            accept_any: false,
            health_timeout: timing::HEALTH_POLL_TIMEOUT,
        };
        let child = Mutex::new(None);
        // This start's own, so an earlier server's end can't fail it.
        let status = Arc::new(Mutex::new(SidecarStatus::Stopped));
        start_sidecar(&host, spec, &child, &status, &log).await?;
        Ok(Started {
            url: base_url(ports::NANO),
            status,
            child: child.into_inner(),
        })
    })
}

impl NanoServer {
    fn new(start: Starter) -> Self {
        Self {
            run: Mutex::new(None),
            next_id: AtomicU64::new(1),
            uses: Uses::default(),
            log: new_log_buffer(),
            start,
        }
    }

    /// Nano, started if it isn't up. `failed` is a run that didn't answer:
    /// it is stopped first, unless somebody else already has.
    async fn running(
        &self,
        transcriber: &Transcriber,
        failed: Option<u64>,
    ) -> Result<Running, String> {
        let mut run = self.run.lock().await;
        if let Some(r) = run.as_ref().filter(|r| failed != Some(r.id)) {
            if *r.started.status.lock().await == SidecarStatus::Ready {
                return Ok(Running {
                    id: r.id,
                    url: r.started.url.clone(),
                    client: r.client.clone(),
                });
            }
        }
        stop_run(&mut run).await;
        let files = nano_files(&transcriber.models_dir).ok_or("its files are missing")?;
        info!("Starting Cohere Nano for voice input");
        let started = (self.start)(transcriber.sidecars.clone(), files, self.log.clone()).await?;
        let status = started.status.clone();
        let r = run.insert(Run {
            id: self.next_id.fetch_add(1, Ordering::SeqCst),
            started,
            client: http_client_with_bearer(ANSWER_TIMEOUT, api_key()),
        });
        let running = Running {
            id: r.id,
            url: r.started.url.clone(),
            client: r.client.clone(),
        };
        if let Err(e) = wait_ready(&status).await {
            stop_run(&mut run).await;
            return Err(e);
        }
        Ok(running)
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
    let Some(Run { started, .. }) = run.take() else {
        return;
    };
    // First, so its end isn't logged as a failure.
    *started.status.lock().await = SidecarStatus::Stopped;
    if let Some(Err(e)) = started.child.map(SidecarChild::kill) {
        warn!("Cohere Nano didn't stop: {e}");
    }
}

struct Inner {
    nano: NanoServer,
    /// voice input's own whisper-server, for this computer's microphone.
    whisper: WhisperServer,
    whisper_uses: Uses,
    /// Held while whisper starts or stops for being idle.
    whisper_start: Mutex<()>,
    /// Held while Nano downloads, so a second phrase waits for the files
    /// instead of being told that they are on their way.
    fetching: Mutex<()>,
    /// The last time Nano couldn't be had: when, what failed, and why.
    out_of_reach: std::sync::Mutex<Option<(Instant, &'static str, String)>>,
    last: std::sync::Mutex<Server>,
}

/// Voice input's speech to text. Clones share the servers.
#[derive(Clone)]
pub struct SpeechToText(Arc<Inner>);

impl Default for SpeechToText {
    fn default() -> Self {
        Self::with(NanoServer::new(Box::new(start_nano)), WhisperServer::new())
    }
}

/// Keeps a server up. The last one dropped plans the stop.
struct Hold {
    stt: SpeechToText,
    server: Server,
    /// A lease may be dropped on a thread with no runtime.
    runtime: tokio::runtime::Handle,
}

impl Hold {
    fn new(stt: &SpeechToText, server: Server) -> Self {
        let uses = stt.uses(server);
        uses.held.fetch_add(1, Ordering::SeqCst);
        uses.generation.fetch_add(1, Ordering::SeqCst);
        *stt.0.last.lock_or_recover() = server;
        Self {
            stt: stt.clone(),
            server,
            runtime: tokio::runtime::Handle::current(),
        }
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        let uses = self.stt.uses(self.server);
        if uses.held.fetch_sub(1, Ordering::SeqCst) != 1 {
            return;
        }
        let generation = uses.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let (stt, server) = (self.stt.clone(), self.server);
        self.runtime.spawn(async move {
            tokio::time::sleep(IDLE_STOP).await;
            stt.stop_if_idle(server, generation).await;
        });
    }
}

/// What hears for a lease.
enum Ears {
    Nano(#[allow(dead_code, reason = "held for its drop")] Hold),
    Whisper(Whisper),
}

struct Whisper {
    model: PathBuf,
    /// Why it stands in for Nano, when it does.
    notice: Option<String>,
    hold: WhisperHold,
}

enum WhisperHold {
    Here(#[allow(dead_code, reason = "held for its drop")] Hold),
    Browser(#[allow(dead_code, reason = "held for its drop")] WhisperLease),
}

impl SpeechToText {
    pub fn new() -> Self {
        Self::default()
    }

    fn with(nano: NanoServer, whisper: WhisperServer) -> Self {
        Self(Arc::new(Inner {
            nano,
            whisper,
            whisper_uses: Uses::default(),
            whisper_start: Mutex::new(()),
            fetching: Mutex::new(()),
            out_of_reach: std::sync::Mutex::new(None),
            last: std::sync::Mutex::new(Server::Nano),
        }))
    }

    /// Start what `wants` names, downloading it the first time, and hold it
    /// until the lease is dropped.
    pub async fn lease(&self, host: &SpeechHost<'_>, wants: Wants) -> Result<SpeechLease, String> {
        let transcriber = host.transcriber;
        let ears = match wants.model {
            SpeechModel::Nano => self.nano(host, &wants).await?,
            SpeechModel::LargeV3Turbo => {
                let model = crate::models::whisper_turbo_ready(host.models, host.progress)
                    .await
                    .map_err(|e| format!("The speech model couldn't be downloaded: {e}"))?;
                if wants.mic == Mic::Here {
                    // Without it whisper makes up words for silence, but works.
                    let sink = host.progress;
                    if let Err(e) =
                        crate::models::whisper_vad_model_download(host.models, sink).await
                    {
                        warn!("Voice input's whisper runs without a speech detector: {e}");
                    }
                }
                Ears::Whisper(self.whisper(transcriber, wants.mic, model, None).await?)
            }
        };
        Ok(SpeechLease {
            stt: self.clone(),
            transcriber: transcriber.clone(),
            wants,
            ears: Mutex::new(ears),
        })
    }

    /// Nano, or whisper in its place.
    async fn nano(&self, host: &SpeechHost<'_>, wants: &Wants) -> Result<Ears, String> {
        let recent = self.0.out_of_reach.lock_or_recover().clone();
        if let Some((_, failed, why)) = recent.filter(|(at, ..)| at.elapsed() < TRY_AGAIN) {
            if whisper_on_disk(&host.transcriber.models_dir, wants).is_some() {
                return self.stand_in(host.transcriber, wants, failed, why).await;
            }
        }
        let hold = Hold::new(self, Server::Nano);
        let (failed, why) = match self.start_with_files(host).await {
            Ok(()) => {
                *self.0.out_of_reach.lock_or_recover() = None;
                return Ok(Ears::Nano(hold));
            }
            Err(e) => e,
        };
        *self.0.out_of_reach.lock_or_recover() = Some((Instant::now(), failed, why.clone()));
        self.stand_in(host.transcriber, wants, failed, why).await
    }

    async fn start_with_files(&self, host: &SpeechHost<'_>) -> Result<(), (&'static str, String)> {
        {
            let _one = self.0.fetching.lock().await;
            nano_ready(host.models, host.progress)
                .await
                .map_err(|e| ("couldn't be downloaded", e))?;
        }
        let started = self.0.nano.running(host.transcriber, None).await;
        started.map(drop).map_err(|e| ("couldn't start", e))
    }

    /// A whisper model that is already on this computer, because Nano
    /// `failed`; with none, that failure.
    async fn stand_in(
        &self,
        transcriber: &Transcriber,
        wants: &Wants,
        failed: &str,
        why: String,
    ) -> Result<Ears, String> {
        let Some(model) = whisper_on_disk(&transcriber.models_dir, wants) else {
            return Err(format!("Cohere Nano {failed}: {why}"));
        };
        let name = if language_for(&model) == "en" {
            "base.en"
        } else {
            "large-v3-turbo"
        };
        warn!("Voice input uses whisper {name}: Cohere Nano {failed}: {why}");
        let notice = format!("Cohere Nano {failed}, so voice input uses Whisper {name}.");
        self.whisper(transcriber, wants.mic, model, Some(notice))
            .await
            .map(Ears::Whisper)
    }

    async fn whisper(
        &self,
        transcriber: &Transcriber,
        mic: Mic,
        model: PathBuf,
        notice: Option<String>,
    ) -> Result<Whisper, String> {
        let hold = match mic {
            Mic::Browser => {
                *self.0.last.lock_or_recover() = Server::Video;
                WhisperHold::Browser(transcriber.lease(&model).await?)
            }
            Mic::Here => {
                let hold = Hold::new(self, Server::Whisper);
                let vad = crate::models::whisper_vad_model_path(&transcriber.models_dir);
                let vad = vad.map(|p| p.to_string_lossy().into_owned());
                let _one = self.0.whisper_start.lock().await;
                let whisper = &self.0.whisper;
                whisper
                    .start(
                        &transcriber.sidecars,
                        &model.to_string_lossy(),
                        vad.as_deref(),
                    )
                    .await?;
                whisper.wait_ready(Duration::from_secs(60)).await?;
                WhisperHold::Here(hold)
            }
        };
        Ok(Whisper {
            model,
            notice,
            hold,
        })
    }

    fn uses(&self, server: Server) -> &Uses {
        match server {
            Server::Nano => &self.0.nano.uses,
            Server::Whisper | Server::Video => &self.0.whisper_uses,
        }
    }

    async fn stop_if_idle(&self, server: Server, generation: u64) {
        let idle = || self.uses(server).idle_since(generation);
        // Asked under the lock a start takes, so none is stopped as it begins.
        if server == Server::Nano {
            let mut run = self.0.nano.run.lock().await;
            if idle() {
                stop_run(&mut run).await;
            }
        } else {
            let _one = self.0.whisper_start.lock().await;
            if idle() {
                let _ = self.0.whisper.stop().await;
            }
        }
    }

    /// Stop the servers, as Haruspex closes.
    pub async fn stop(&self) {
        stop_run(&mut *self.0.nano.run.lock().await).await;
        let _ = self.0.whisper.stop().await;
    }

    /// The log of the server voice input used last.
    pub async fn logs(&self, transcriber: &Transcriber) -> Vec<String> {
        let last = *self.0.last.lock_or_recover();
        match last {
            Server::Nano => snapshot_logs(&self.0.nano.log).await,
            Server::Whisper => self.0.whisper.get_logs().await,
            Server::Video => transcriber.whisper.0.get_logs().await,
        }
    }

    pub async fn clear_logs(&self, transcriber: &Transcriber) {
        let last = *self.0.last.lock_or_recover();
        match last {
            Server::Nano => clear_logs(&self.0.nano.log).await,
            Server::Whisper => self.0.whisper.clear_logs().await,
            Server::Video => transcriber.whisper.0.clear_logs().await,
        }
    }
}

/// The whisper model on this computer that can stand in for Nano:
/// large-v3-turbo, or base.en for someone who may be speaking English.
fn whisper_on_disk(models_dir: &Path, wants: &Wants) -> Option<PathBuf> {
    let model = crate::video::transcribe::model_for(models_dir)?;
    let english = matches!(wants.language(), None | Some("en"));
    (english || model.ends_with(WHISPER_VIDEO_MODEL)).then_some(model)
}

/// A hold on what hears voice input. While it is out, the server stays up.
pub struct SpeechLease {
    stt: SpeechToText,
    transcriber: Transcriber,
    wants: Wants,
    /// Also keeps what is heard in order.
    ears: Mutex<Ears>,
}

impl SpeechLease {
    /// The notice when whisper already stands in for Nano.
    pub async fn notice(&self) -> Option<String> {
        match &*self.ears.lock().await {
            Ears::Nano(_) => None,
            Ears::Whisper(w) => w.notice.clone(),
        }
    }

    /// What a mono 16-bit WAV at 16 kHz says.
    ///
    /// A Nano that died is started once more and asked again. When that
    /// fails too, whisper hears it, and whatever else this lease is given.
    pub async fn transcribe(&self, wav: Vec<u8>) -> Result<Heard, String> {
        let mut ears = self.ears.lock().await;
        if matches!(*ears, Ears::Nano(_)) {
            let why = match self.ask_nano(&wav).await {
                Ok(text) => return Ok(Heard { text, notice: None }),
                Err(Failed::Refused(e)) => return Err(e),
                Err(Failed::Gone(e)) => e,
            };
            *ears = self
                .stt
                .stand_in(&self.transcriber, &self.wants, "stopped working", why)
                .await?;
        }
        match &*ears {
            Ears::Whisper(w) => self.ask_whisper(w, wav).await,
            Ears::Nano(_) => Err("Cohere Nano stopped working.".into()),
        }
    }

    async fn ask_whisper(&self, whisper: &Whisper, wav: Vec<u8>) -> Result<Heard, String> {
        let language = language_for(&whisper.model);
        let text = match whisper.hold {
            WhisperHold::Here(_) => self.stt.0.whisper.transcribe(wav, language).await?,
            WhisperHold::Browser(_) => {
                let server = &self.transcriber.whisper.0;
                let (segments, _) = server.transcribe_segments(wav, language).await?;
                joined(segments.iter().map(|s| s.text.as_str()))
            }
        };
        Ok(Heard {
            text,
            notice: whisper.notice.clone(),
        })
    }

    /// What Nano hears: "" without asking it when nobody speaks.
    async fn ask_nano(&self, wav: &[u8]) -> Result<String, Failed> {
        let samples = samples(wav)
            .ok_or_else(|| Failed::Refused("The recording isn't a WAV file.".into()))?;
        let pieces = tokio::task::spawn_blocking(move || {
            pieces_with_voice(&samples)
                .into_iter()
                .map(|piece| wav_of(&samples[piece]))
                .collect::<Vec<_>>()
        })
        .await
        .map_err(|e| Failed::Refused(format!("Reading the recording failed: {e}")))?;
        let mut said = Vec::with_capacity(pieces.len());
        for piece in pieces {
            said.push(self.ask_nano_twice(piece).await?);
        }
        Ok(joined(said.iter().map(String::as_str)))
    }

    async fn ask_nano_twice(&self, wav: Vec<u8>) -> Result<String, Failed> {
        let nano = &self.stt.0.nano;
        let language = self.wants.language();
        let start = |failed| async move {
            let running = nano.running(&self.transcriber, failed).await;
            running.map_err(Failed::Gone)
        };
        let running = start(None).await?;
        match ask(&running, wav.clone(), language).await {
            Err(Failed::Gone(why)) => {
                warn!("Cohere Nano stopped answering, starting it again: {why}");
                ask(&start(Some(running.id)).await?, wav, language).await
            }
            answer => answer,
        }
    }
}

/// Writes a conversation down over a lease, which it holds as long as the
/// conversation lasts.
pub struct ConversationSpeech(Arc<Listening>);

struct Listening {
    lease: SpeechLease,
    /// The notice that was told last.
    told: std::sync::Mutex<Option<String>>,
    tell: Box<dyn Fn(String) + Send + Sync>,
}

impl ConversationSpeech {
    /// `tell` gets the notice when whisper takes over from Nano. One that
    /// `lease` has already isn't new: getting voice input ready told it.
    pub async fn new(lease: SpeechLease, tell: impl Fn(String) + Send + Sync + 'static) -> Self {
        let told = std::sync::Mutex::new(lease.notice().await);
        let tell = Box::new(tell);
        Self(Arc::new(Listening { lease, told, tell }))
    }
}

impl Transcribe for ConversationSpeech {
    fn transcribe(&self, wav: Vec<u8>) -> BoxFuture<Result<String, String>> {
        let listening = Arc::clone(&self.0);
        Box::pin(async move {
            let Heard { text, notice } = listening.lease.transcribe(wav).await?;
            let mut told = listening.told.lock_or_recover();
            let before = std::mem::replace(&mut *told, notice.clone());
            drop(told);
            if let Some(message) = notice.filter(|n| before.as_ref() != Some(n)) {
                (listening.tell)(message);
            }
            Ok(text)
        })
    }
}

/// One piece's words. Nano's `/v1/audio/transcriptions` is this request
/// underneath, but doesn't say how likely the words are.
async fn ask(nano: &Running, wav: Vec<u8>, language: Option<&str>) -> Result<String, Failed> {
    let sound = serde_json::json!({
        "type": "input_audio",
        "input_audio": { "data": BASE64.encode(wav), "format": "wav" },
    });
    let mut messages = vec![serde_json::json!({ "role": "user", "content": [sound] })];
    if let Some(language) = language {
        let task = format!("<|verbatim|><|{language}|>");
        messages.insert(0, serde_json::json!({ "role": "system", "content": task }));
    }
    let gone = |e: reqwest::Error| Failed::Gone(e.without_url().to_string());
    let answer = nano
        .client
        .post(format!("{}/v1/chat/completions", nano.url))
        .json(&serde_json::json!({
            "messages": messages,
            "temperature": 0,
            "logprobs": true,
            "top_logprobs": 20,
        }))
        .send()
        .await
        .map_err(gone)?;
    let status = answer.status();
    let body = answer.text().await.map_err(gone)?;
    if !status.is_success() {
        let start: String = body.chars().take(300).collect();
        return Err(Failed::Refused(format!("Cohere Nano: {status}: {start}")));
    }
    let answer: Answer = serde_json::from_str(&body)
        .map_err(|e| Failed::Refused(format!("Cohere Nano's answer: {e}")))?;
    let Some(choice) = answer.choices.into_iter().next() else {
        return Err(Failed::Refused("Cohere Nano's answer is empty.".into()));
    };
    if choice.logprobs.is_some_and(|l| l.are_a_guess(language)) {
        return Ok(String::new());
    }
    Ok(choice.message.content.unwrap_or_default())
}

#[derive(Deserialize)]
struct Answer {
    choices: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
    message: Message,
    logprobs: Option<Tokens>,
}

#[derive(Deserialize)]
struct Message {
    content: Option<String>,
}

/// What Nano wrote, token by token, the one that ends it too.
#[derive(Deserialize)]
struct Tokens {
    content: Vec<Token>,
}

#[derive(Deserialize)]
struct Token {
    token: String,
    logprob: f32,
    /// This one and the others it could have been.
    #[serde(default)]
    top_logprobs: Vec<Token>,
}

impl Token {
    /// How likely those of the tokens it could have been were that `are` so.
    fn others(&self, are: impl Fn(&Token) -> bool) -> f32 {
        let alike = self.top_logprobs.iter().filter(|t| are(t));
        alike.map(|t| t.logprob.exp()).sum()
    }

    fn is_blank(&self) -> bool {
        self.token.trim().is_empty()
    }

    /// Whether the writing stops here.
    fn is_end(&self) -> bool {
        self.token.is_empty()
    }
}

impl Tokens {
    /// Whether these few words are what Nano makes of a cough: "no words" was
    /// nearly as likely. It writes "no words" as an end, or as a blank and then
    /// an end.
    fn are_a_guess(&self, language: Option<&str>) -> bool {
        let Some(first) = self.content.first() else {
            return false;
        };
        let (word, none) = match self.content.get(1) {
            // Most Chinese and many Japanese phrases begin with a blank too, so
            // what follows it tells whether there were words.
            Some(second) if first.is_blank() && !second.is_blank() => {
                (second, second.others(Token::is_end))
            }
            // So a blank instead of a word in their writing may have begun
            // other words. But when Japanese is named, it is mostly a cough.
            _ if first.token.contains(unspaced) && language != Some("ja") => {
                (first, first.others(Token::is_end))
            }
            _ => (first, first.others(Token::is_blank)),
        };
        self.content.len() <= FEW_TOKENS && none * NEARLY >= word.logprob.exp()
    }
}

/// The samples of a mono 16-bit WAV.
fn samples(wav: &[u8]) -> Option<Vec<f32>> {
    let (pairs, _) = wav[crate::wav::wav_data_start(wav)?..].as_chunks::<2>();
    let sample = |pair: &[u8; 2]| f32::from(i16::from_le_bytes(*pair)) / 32768.0;
    Some(pairs.iter().map(sample).collect())
}

fn wav_of(samples: &[f32]) -> Vec<u8> {
    let pcm: Vec<u8> = samples
        .iter()
        .flat_map(|s| ((s * 32768.0) as i16).to_le_bytes())
        .collect();
    crate::wav::wav_from_pcm16(&pcm, RATE)
}

/// Chinese and Japanese characters, which have no spaces between words.
fn unspaced(c: char) -> bool {
    matches!(c, '\u{3000}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ff00}'..='\u{ffef}')
}

/// Pieces of speech as one line. Chinese and Japanese put no space between
/// sentences.
fn joined<'a>(pieces: impl Iterator<Item = &'a str>) -> String {
    let mut line = String::new();
    for piece in pieces.map(str::trim).filter(|p| !p.is_empty()) {
        if line.chars().last().is_some_and(|c| !unspaced(c)) {
            line.push(' ');
        }
        line.push_str(piece);
    }
    line
}

#[cfg(test)]
#[path = "stt_tests.rs"]
mod tests;
