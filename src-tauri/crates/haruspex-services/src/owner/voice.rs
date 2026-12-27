//! Spoken conversations with a browser (`haruspex_core::http_api::VoiceHost`):
//! the conversation engine, with the page's microphone and speakers at the
//! other end of a socket. The browser takes out the echo, and only it knows
//! what has sounded, so [`PageSpeech`] follows what it says of that.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use haruspex_core::http_api::voice::{
    FromPage, ToPage, VoiceCaller, VoiceChannels, VoiceFuture, VoiceHost, VoiceOrder,
};
use haruspex_core::settings::personal::value_for;
use serde_json::Value;
use tokio::sync::Notify;
use tokio::time::Instant;

use super::host_rpc::{stored_proxy, HostRpcEnv};
use super::speech::DEFAULT_VOICE;
use crate::db::{InstanceDb, UserDb};
use crate::models::{voice_turn_model_download, voice_turn_model_path, ModelManager, ProgressSink};
use crate::pocket_tts;
use crate::runtimes::resolve_binary;
use crate::server_util::BoxFuture;
use crate::stt::{ConversationSpeech, Mic, SpeechHost, SpeechModel, Wants};
use crate::sync_util::LockExt;
use crate::voice::echo::RATE;
use crate::voice::engine::{
    room_audio, Conversation, ConversationHost, ConversationOptions, EchoMode, HoldSource,
    RoomAudio, RoomAudioEnd, Transcribe,
};
use crate::voice::events::{ConversationEvent, ConversationStop, EventSink};
use crate::voice::speech::{SampleSink, SpeechOutput, Synthesize};
use crate::voice::synth::{ConversationVoice, KokoVoice, VoiceParts};
use crate::voice::turn::{TurnDetector, TurnJudge};
use crate::wav::pcm16;

/// A page that doesn't say when its speech has gone quiet is taken to be quiet
/// this long after its last sound, a pause or a clear.
const QUIET_WITHIN: Duration = Duration::from_secs(2);
/// The longest sentence a page may have spoken: about four minutes.
const MOST_CHARS: usize = 4000;
/// How far from now a page can put the end of its speech, in ms.
const MOST_LATENCY: f64 = 5000.0;

static SESSIONS: AtomicU32 = AtomicU32::new(0);

/// Conversations over a host's own speech models and voices.
pub struct EngineVoice {
    env: Arc<dyn HostRpcEnv>,
    /// Held while one gets ready: two would download the same files.
    starting: Arc<tokio::sync::Mutex<()>>,
}

impl EngineVoice {
    pub fn new(env: Arc<dyn HostRpcEnv>) -> Self {
        Self {
            env,
            starting: Arc::default(),
        }
    }
}

impl VoiceHost for EngineVoice {
    fn unavailable(&self) -> Option<String> {
        let any = |tools: [&str; 2]| tools.iter().any(|tool| resolve_binary(tool).is_ok());
        let talks = any(["llama-server", "whisper-server"]) && any(["pocket-tts", "koko"]);
        (!talks).then(|| "This Haruspex was installed without its speech programs.".into())
    }

    fn converse(&self, caller: VoiceCaller, mut page: VoiceChannels) -> VoiceFuture {
        let session = SESSIONS.fetch_add(1, Ordering::Relaxed) + 1;
        let (env, starting) = (Arc::clone(&self.env), Arc::clone(&self.starting));
        let to_page = page.to_page.clone();
        // On a task of its own, which goes on when the page leaves: a server
        // that it is starting has to be kept track of.
        let ready = async move {
            let _one = starting.lock().await;
            get_ready(&*env, session, &caller, &to_page).await
        };
        Box::pin(async move {
            let mut ready = tokio::spawn(ready);
            let gear = loop {
                tokio::select! {
                    gear = &mut ready => {
                        break gear.map_err(|e| format!("The start broke off: {e}"))??;
                    }
                    // Nobody listens yet.
                    Some(_) = page.from_page.recv() => {}
                }
            };
            talk(session, gear, page, room_audio(RATE)).await
        })
    }
}

/// What a conversation hears and speaks with.
struct Gear {
    transcribe: Arc<dyn Transcribe>,
    synthesize: Arc<dyn Synthesize>,
    judge: Arc<dyn TurnJudge>,
    /// Told when no voice can speak any more.
    speechless: Arc<Notify>,
}

/// What Settings → Audio says.
struct Wanted {
    hears: Wants,
    /// Conversation voice.
    voice: String,
    /// The Text-to-Speech voice, which Kokoro uses.
    kokoro: String,
}

/// The speech model is the host's, and the rest is `user`'s own.
fn wanted(instance: &InstanceDb, user: &UserDb) -> Wanted {
    let setting = |key| value_for(instance, user, key).unwrap_or_default();
    let text = |key, default: &str| match setting(key) {
        Value::String(text) if !text.is_empty() => text,
        _ => default.to_string(),
    };
    Wanted {
        hears: Wants {
            model: serde_json::from_value::<SpeechModel>(setting("speechModel"))
                .unwrap_or_default(),
            language: text("speechLanguage", "en"),
            mic: Mic::Here,
        },
        voice: text("conversationVoice", ""),
        kokoro: text("ttsVoice", DEFAULT_VOICE),
    }
}

/// Fetch and start what `caller`'s settings name, as the desktop's window does
/// for a conversation of its own.
async fn get_ready(
    env: &dyn HostRpcEnv,
    session: u32,
    caller: &VoiceCaller,
    to_page: &ToPage,
) -> Result<Gear, String> {
    let db = env.db();
    let scope = env.scopes().get(caller.user_id.as_deref())?;
    let wanted = wanted(db, &scope.db);
    let (models, media) = (env.models(), env.media_host());
    models.set_proxy(stored_proxy(db)).await;
    let progress = env.progress();
    let tell = {
        let to_page = to_page.clone();
        move |message| to_page.tell(&ConversationEvent::Notice { session, message })
    };

    let host = SpeechHost {
        transcriber: &media.transcriber,
        models,
        progress: &*progress,
    };
    let lease = env.speech_to_text().lease(&host, wanted.hears).await?;
    let turn_model = match voice_turn_model_path(models) {
        Some(path) => path,
        None => voice_turn_model_download(models, &*progress)
            .await
            .map_err(|e| format!("The turn detector couldn't be downloaded: {e}"))?,
    };
    let judge = tokio::task::spawn_blocking(move || TurnDetector::load(turn_model.as_ref()))
        .await
        .map_err(|e| format!("Couldn't load the turn detector: {e}"))??;

    let voices_root = crate::voices::voices_dir_in(&scope.paths.root);
    let voice = fetch_voice(models, &*progress, &voices_root, wanted.voice, &tell).await;
    let parts = VoiceParts {
        pocket: env.pocket_tts(),
        kokoro: KokoVoice {
            koko: media.koko,
            voice: wanted.kokoro,
            sidecars: media.sidecars,
            data_dir: env.data_dir().ok(),
        },
        models_dir: models.models_dir(),
        voices_root: &voices_root,
    };
    let speechless = Arc::new(Notify::new());
    let gone = {
        let speechless = Arc::clone(&speechless);
        move || speechless.notify_one()
    };
    let synthesize = ConversationVoice::ready(&voice, parts, tell.clone(), gone).await?;
    Ok(Gear {
        transcribe: Arc::new(ConversationSpeech::new(lease, tell).await),
        synthesize: Arc::new(synthesize),
        judge: Arc::new(judge),
        speechless,
    })
}

/// Fetch the voice that `setting` names. Kokoro when it can't be had, and
/// `tell` hears why.
async fn fetch_voice(
    models: &ModelManager,
    progress: ProgressSink<'_>,
    voices_root: &std::path::Path,
    setting: String,
    tell: impl Fn(String),
) -> String {
    match pocket_tts::download(models, progress, voices_root, &setting).await {
        Ok(true) => return setting,
        Ok(false) => {}
        Err(why) => tell(format!(
            "Kokoro is speaking, because the conversation voice wasn't downloaded: {why}"
        )),
    }
    "kokoro".into()
}

/// Hold a conversation with a page until it leaves or nothing can speak any
/// more.
async fn talk(
    session: u32,
    gear: Gear,
    mut page: VoiceChannels,
    (room, room_end): (RoomAudio, RoomAudioEnd),
) -> Result<(), String> {
    let speech = Arc::new(PageSpeech::default());
    let over = Arc::new(Notify::new());
    let events: EventSink = {
        let (to_page, over) = (page.to_page.clone(), Arc::clone(&over));
        Arc::new(move |event| {
            to_page.tell(&event);
            if let ConversationEvent::Stopped { .. } = event {
                over.notify_one();
            }
        })
    };
    let options = ConversationOptions {
        echo: EchoMode::Upstream,
        take_turns: page.take_turns,
    };
    let host = ConversationHost {
        transcribe: gear.transcribe,
        synthesize: Arc::new(AsItGoes {
            voice: gear.synthesize,
            to_page: page.to_page.clone(),
        }),
        judge: gear.judge,
        output: Box::new(PageOutput {
            speech: Arc::clone(&speech),
            to_page: page.to_page.clone(),
        }),
        events: Arc::clone(&events),
    };
    let conversation = Conversation::start(session, options, host, room_end)?;
    loop {
        let quiet_at = speech.change(|p| p.quiet_at);
        let said = tokio::select! {
            said = page.from_page.recv() => said,
            () = until(quiet_at) => {
                if speech.change(|p| p.counts_as_quiet(Instant::now())) {
                    room.speech_stopped(0);
                }
                continue;
            }
            () = speech.changed.notified() => continue,
            () = gear.speechless.notified() => {
                log::warn!("Voice conversation {session} has no voice any more");
                conversation.stop(ConversationStop::Speech);
                continue;
            }
            () = over.notified() => return Ok(()),
        };
        match said {
            None => return Ok(()),
            Some(FromPage::Audio(bytes)) => room.mic(samples(&bytes)),
            Some(FromPage::Order(order)) => match order {
                // It has started.
                VoiceOrder::Start { .. } => {}
                VoiceOrder::Say { id, text } if text.chars().nth(MOST_CHARS).is_some() => {
                    let message = "This sentence is too long to be spoken.".into();
                    let id = Some(id);
                    events(ConversationEvent::Error {
                        session,
                        message,
                        id,
                    });
                }
                VoiceOrder::Say { id, text } => conversation.say(id, text),
                VoiceOrder::Hush => conversation.hush(),
                VoiceOrder::Resume => conversation.resume(),
                VoiceOrder::Hold { on } => conversation.hold(HoldSource::Page, on),
                VoiceOrder::Played { id, done: false } => {
                    if speech.change(|p| p.sounds(id, Instant::now())) {
                        room.playing(id);
                    }
                }
                VoiceOrder::Played { id, done: true } => {
                    if speech.change(|p| p.is_done(id, Instant::now())) {
                        room.played(id);
                    }
                }
                VoiceOrder::Silent { latency_ms } => {
                    if speech.change(Playback::is_silent) {
                        let latency = latency_ms.clamp(-MOST_LATENCY, MOST_LATENCY);
                        room.speech_stopped(latency as i32);
                    }
                }
            },
        }
    }
}

async fn until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

fn samples(pcm: &[u8]) -> Vec<f32> {
    let sample = |s: &[u8; 2]| f32::from(i16::from_le_bytes(*s)) / 32768.0;
    pcm.as_chunks::<2>().0.iter().map(sample).collect()
}

/// Begins no sentence while the last ones are still on their way to the page.
/// One that has begun is made to its end: the voices make one at a time, so a
/// slow page that broke off would keep everybody else's waiting.
struct AsItGoes {
    voice: Arc<dyn Synthesize>,
    to_page: ToPage,
}

impl Synthesize for AsItGoes {
    fn stream(&self, text: String, on: SampleSink) -> BoxFuture<Result<(), String>> {
        let (voice, to_page) = (Arc::clone(&self.voice), self.to_page.clone());
        Box::pin(async move {
            to_page.room().await;
            voice.stream(text, on).await
        })
    }
}

/// The page's speakers.
struct PageOutput {
    speech: Arc<PageSpeech>,
    to_page: ToPage,
}

impl SpeechOutput for PageOutput {
    fn play(&mut self, id: u32, samples: Vec<f32>) {
        self.speech.change(|p| p.play(id));
        self.to_page.play(id, &pcm16(&samples));
    }

    fn end(&mut self, id: u32) {
        self.speech.change(|p| p.end(id));
        self.to_page.end(id);
    }

    fn pause(&mut self) {
        self.speech.change(|p| p.pause(Instant::now()));
        self.to_page.pause();
    }

    fn resume(&mut self) {
        self.speech.change(Playback::resume);
        self.to_page.resume();
    }

    fn clear(&mut self) {
        self.speech.change(|p| p.clear(Instant::now()));
        self.to_page.clear();
    }
}

/// [`Playback`], which the engine's thread and the page's messages both change.
#[derive(Default)]
struct PageSpeech {
    playback: Mutex<Playback>,
    /// [`Playback::quiet_at`] may have moved.
    changed: Notify,
}

impl PageSpeech {
    fn change<T>(&self, change: impl FnOnce(&mut Playback) -> T) -> T {
        let mut playback = self.playback.lock_or_recover();
        let before = playback.quiet_at;
        let changed = change(&mut playback);
        if playback.quiet_at != before {
            self.changed.notify_one();
        }
        changed
    }
}

/// Whether the page's speech can be heard, by the same reckoning as the
/// engine's: from when some is sent, or goes on, until it is said to have
/// stopped.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Heard {
    #[default]
    Quiet,
    /// The page hasn't said so, but it must be by now.
    QuietByNow,
    Sounds,
}

/// A sentence that the page has.
struct Sent {
    id: u32,
    /// All of it was sent.
    whole: bool,
}

/// What the page has to play, and what it says of it.
///
/// The engine judges a voice over its own speech only once that has gone quiet,
/// and doesn't listen until then when it takes turns. So a page's word on it
/// must never be about earlier speech, and one that never comes mustn't leave
/// it deaf.
#[derive(Default)]
struct Playback {
    left: VecDeque<Sent>,
    paused: bool,
    heard: Heard,
    /// When it counts as quiet, unless the page says something before that.
    quiet_at: Option<Instant>,
}

impl Playback {
    fn play(&mut self, id: u32) {
        if self.left.back().is_none_or(|sent| sent.id != id) {
            self.left.push_back(Sent { id, whole: false });
        }
        if !self.paused {
            self.go_on();
        }
    }

    fn end(&mut self, id: u32) {
        if let Some(sent) = self.left.iter_mut().find(|sent| sent.id == id) {
            sent.whole = true;
        }
    }

    fn pause(&mut self, now: Instant) {
        self.paused = true;
        self.goes_quiet(now);
    }

    fn resume(&mut self) {
        self.paused = false;
        if !self.left.is_empty() {
            self.go_on();
        }
    }

    fn clear(&mut self, now: Instant) {
        self.left.clear();
        self.goes_quiet(now);
    }

    fn go_on(&mut self) {
        self.heard = Heard::Sounds;
        self.quiet_at = None;
    }

    /// Nothing more is to be heard, unless it is already waited for.
    fn goes_quiet(&mut self, now: Instant) {
        if self.heard == Heard::Sounds && self.quiet_at.is_none() {
            self.quiet_at = Some(now + QUIET_WITHIN);
        }
    }

    /// The page plays the sentence `id` now. False when it was to drop that.
    fn sounds(&mut self, id: u32, now: Instant) -> bool {
        let has = self.left.iter().any(|sent| sent.id == id);
        if has {
            self.go_on();
            if self.paused {
                // It said so before it heard of the pause.
                self.goes_quiet(now);
            }
        }
        has
    }

    /// The page has played the sentence `id` to its end. False when it can't
    /// have.
    fn is_done(&mut self, id: u32, now: Instant) -> bool {
        let at = self
            .left
            .iter()
            .position(|sent| sent.id == id && sent.whole);
        let done = at.and_then(|at| self.left.remove(at)).is_some();
        if done && self.left.is_empty() {
            self.goes_quiet(now);
        }
        done
    }

    /// The page says that its speech has gone quiet. False when it was: that
    /// moment would count for a later one.
    fn is_silent(&mut self) -> bool {
        self.quiet_at = None;
        std::mem::take(&mut self.heard) != Heard::Quiet
    }

    /// Whether it is time to take the speech for quiet.
    fn counts_as_quiet(&mut self, now: Instant) -> bool {
        let is_time = self.quiet_at.is_some_and(|at| at <= now);
        if is_time {
            self.quiet_at = None;
            self.heard = Heard::QuietByNow;
        }
        is_time
    }
}

#[cfg(test)]
#[path = "voice_tests.rs"]
mod tests;
