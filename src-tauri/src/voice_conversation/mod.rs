//! Spoken conversations on this computer's microphone and speakers. The
//! listening and speaking are `haruspex_services::voice::engine`'s; this gives
//! it devices, and the page that started it commands and events. Audio never
//! crosses IPC.

mod output;

use crate::audio::{
    find_output_device, safe_cpal, stream_error_log, MicGuard, MicLock, MicUser, Microphone,
};
use crate::audio_line::{Line, Watch, LOOK};
use crate::models::ModelManager;
use crate::pocket_tts::PocketTts;
use crate::sidecar_util::sidecar_host;
use crate::stt::{ConversationSpeech, SpeechModel};
use crate::sync_util::LockExt;
use crate::tts::TtsEngine;
use haruspex_services::voice::engine::{
    room_audio, Conversation, ConversationHost, ConversationOptions, EchoMode, HoldSource,
    RoomAudio,
};
use haruspex_services::voice::events::{ConversationEvent, ConversationStop, EventSink};
use haruspex_services::voice::synth::{ConversationVoice, KokoVoice, VoiceParts};
use haruspex_services::voice::turn::TurnDetector;
use log::{info, warn};
use output::{endless_speech, Progress};
use rodio::{DeviceSinkBuilder, MixerDeviceSink};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State, Window};
use tokio::time::MissedTickBehavior;

const EVENT: &str = "voice://conversation";
/// The speakers stay open this long after a conversation, until the last of
/// its speech has faded out. Closing them at once would click.
const LAST_SOUND: Duration = Duration::from_millis(300);

/// A conversation with everything that it keeps open.
struct Active {
    session: u32,
    /// The label of the window that started it.
    window: String,
    conversation: Conversation,
    mic: cpal::Stream,
    speakers: MixerDeviceSink,
    guard: MicGuard,
}

impl Active {
    fn end(self, reason: ConversationStop) {
        info!("Voice conversation {} is over: {reason:?}", self.session);
        self.conversation.stop(reason);
        drop(self.mic);
        drop(self.guard);
        let speakers = self.speakers;
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(LAST_SOUND).await;
            drop(speakers);
        });
    }
}

#[derive(Default)]
enum Stage {
    #[default]
    Off,
    /// Also after a start that failed. [`MicLock`] is what lets only one start.
    Starting {
        window: String,
        cancelled: bool,
    },
    On(Box<Active>),
}

/// The conversation of this computer's microphone: at most one, whatever
/// window it is in.
#[derive(Default)]
pub struct VoiceConversation {
    stage: Mutex<Stage>,
    sessions: AtomicU32,
}

impl VoiceConversation {
    fn begin(&self, window: &str) {
        *self.stage.lock_or_recover() = Stage::Starting {
            window: window.to_string(),
            cancelled: false,
        };
    }

    /// Ends the conversation `window` started, or the start that is under way.
    /// For a window or a page that is gone too: nobody would be left to turn
    /// the microphone off.
    pub fn end_in(&self, window: &str) {
        self.end_where(|w| w == window);
    }

    /// Ends whatever conversation there is, before its voice is stopped: it
    /// would start that again.
    pub fn end_all(&self) {
        self.end_where(|_| true);
    }

    fn end_where(&self, which: impl Fn(&str) -> bool) {
        match &mut *self.stage.lock_or_recover() {
            Stage::Starting { window, cancelled } if which(window) => *cancelled = true,
            _ => {}
        }
        self.end(ConversationStop::User, |active| which(&active.window));
    }

    fn end(&self, reason: ConversationStop, which: impl Fn(&Active) -> bool) {
        let mut stage = self.stage.lock_or_recover();
        let ended = match &*stage {
            Stage::On(active) if which(active) => std::mem::take(&mut *stage),
            _ => return,
        };
        // Closing a device can take a moment.
        drop(stage);
        if let Stage::On(active) = ended {
            active.end(reason);
        }
    }

    /// Gives an order to the conversation that `which` picks. False when it
    /// isn't running.
    fn tell(&self, which: impl Fn(&Active) -> bool, order: impl FnOnce(&Conversation)) -> bool {
        match &*self.stage.lock_or_recover() {
            Stage::On(active) if which(active) => {
                order(&active.conversation);
                true
            }
            _ => false,
        }
    }
}

/// Who has to know of a device's errors.
fn on_error(line: Arc<Line>, room: RoomAudio) -> impl FnMut(&cpal::Error) + Clone + Send + 'static {
    move |err| {
        line.error(err);
        if err.kind() == cpal::ErrorKind::Xrun {
            room.broke_off();
        }
    }
}

/// The speakers the settings name, or the system default.
fn open_speakers(
    name: Option<&str>,
    mut on_error: impl FnMut(&cpal::Error) + Clone + Send + 'static,
) -> Result<MixerDeviceSink, String> {
    let mut log_error = stream_error_log("Voice conversation's speakers");
    let on_error = move |err: cpal::Error| {
        log_error(&err);
        on_error(&err);
    };
    let device = find_output_device(name.unwrap_or_default());
    safe_cpal("speakers", || {
        let builder = match device {
            Some(device) => DeviceSinkBuilder::from_device(device),
            None => DeviceSinkBuilder::from_default_device(),
        };
        let mut speakers = builder
            .and_then(|b| b.with_error_callback(on_error).open_sink_or_fallback())
            .map_err(|e| format!("The speakers couldn't be opened: {e}"))?;
        speakers.log_on_drop(false);
        Ok(speakers)
    })
}

/// Follows what the engine can't see until the conversation is over: a lost
/// device, and an answer read aloud (F3), which plays outside the sound that
/// the echo canceller knows.
fn watch(app: AppHandle, session: u32, lines: [Arc<Line>; 2]) {
    tauri::async_runtime::spawn(async move {
        let conversations = app.state::<VoiceConversation>();
        let this = |active: &Active| active.session == session;
        let mut lines = lines.map(Watch::new);
        let mut look = tokio::time::interval(LOOK);
        look.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            look.tick().await;
            // Each line has to be looked at every time.
            let [mic, speakers] = lines.each_mut().map(Watch::is_lost);
            if mic || speakers {
                let what = if mic { "microphone" } else { "speakers" };
                warn!("Voice conversation {session} lost the {what}");
                return conversations.end(ConversationStop::Device, this);
            }
            let reading = app.state::<TtsEngine>().is_playing();
            if !conversations.tell(this, |c| c.hold(HoldSource::ReadAloud, reading)) {
                return;
            }
        }
    });
}

/// Start a conversation in the window that asks; returns its session id. Its
/// events go to that window. The page gets speech to text, the turn detector
/// and the voice ready first, so that a download shows its progress.
///
/// `voice` is Settings → Audio → Conversation voice, or `kokoro` when that
/// one's download failed. `tts_voice` is the one Kokoro speaks in.
///
/// `Started` can arrive before this returns.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn voice_conversation_start(
    app: AppHandle,
    window: Window,
    conversations: State<'_, VoiceConversation>,
    mic: State<'_, MicLock>,
    tts: State<'_, TtsEngine>,
    pocket: State<'_, PocketTts>,
    models: State<'_, ModelManager>,
    device_name: Option<String>,
    output_device: Option<String>,
    voice: String,
    tts_voice: String,
    speech_model: SpeechModel,
    speech_language: String,
    turn_model_path: String,
) -> Result<u32, String> {
    let guard = mic.try_take(MicUser::Conversation)?;
    conversations.begin(window.label());
    let lease = crate::stt::lease(&app, speech_model, speech_language).await?;
    let judge = tokio::task::spawn_blocking(move || TurnDetector::load(turn_model_path.as_ref()))
        .await
        .map_err(|e| format!("Couldn't load the turn detector: {e}"))??;

    let session = conversations.sessions.fetch_add(1, Ordering::SeqCst) + 1;
    let events: EventSink = {
        let (app, label) = (app.clone(), window.label().to_string());
        Arc::new(move |event| {
            let _ = app.emit_to(&label, EVENT, event);
        })
    };
    let tell = {
        let events = Arc::clone(&events);
        move |message| events(ConversationEvent::Notice { session, message })
    };
    let gone = {
        let app = app.clone();
        move || {
            warn!("Voice conversation {session} has no voice any more");
            let this = |active: &Active| active.session == session;
            app.state::<VoiceConversation>()
                .end(ConversationStop::Speech, this);
        }
    };
    let parts = VoiceParts {
        pocket: &pocket,
        kokoro: KokoVoice {
            koko: tts.koko(),
            voice: tts_voice,
            sidecars: sidecar_host(&app),
            data_dir: crate::app_paths::data_dir(&app).ok(),
        },
        models_dir: models.models_dir(),
        voices_root: &crate::voices::voices_dir(&app)?,
    };
    let synthesize = Arc::new(ConversationVoice::ready(&voice, parts, tell.clone(), gone).await?);
    let transcribe = Arc::new(ConversationSpeech::new(lease, tell).await);

    let microphone = Microphone::find(device_name.as_deref())?;
    let (room, room_end) = room_audio(microphone.rate());
    let mic_line = Arc::new(Line::default());
    let speaker_line = Arc::new(Line::default());

    let (played, line) = (room.clone(), Arc::clone(&speaker_line));
    let (output, speech) = endless_speech(move |progress| match progress {
        Progress::Samples(samples) => {
            line.sound();
            played.speakers(samples);
        }
        Progress::Playing(id) => played.playing(id),
        Progress::Played(id) => played.played(id),
    });
    let speakers = open_speakers(
        output_device.as_deref(),
        on_error(Arc::clone(&speaker_line), room.clone()),
    )?;
    speakers.mixer().add(speech);

    let heard = Arc::clone(&mic_line);
    let mic_failed = on_error(Arc::clone(&mic_line), room.clone());
    let mic = microphone.open(
        move |samples| {
            heard.sound();
            room.mic(samples.to_vec());
        },
        mic_failed,
    )?;

    let options = ConversationOptions {
        echo: EchoMode::Here,
        take_turns: false,
    };
    let host = ConversationHost {
        transcribe,
        synthesize,
        judge: Arc::new(judge),
        output: Box::new(output),
        events,
    };
    {
        let mut stage = conversations.stage.lock_or_recover();
        if let Stage::Starting {
            cancelled: true, ..
        } = *stage
        {
            return Err("The conversation was turned off before it started.".into());
        }
        *stage = Stage::On(Box::new(Active {
            session,
            window: window.label().to_string(),
            conversation: Conversation::start(session, options, host, room_end)?,
            mic,
            speakers,
            guard,
        }));
    }
    watch(app, session, [mic_line, speaker_line]);
    Ok(session)
}

/// End this window's conversation, also one that is still starting, and let
/// the microphone go. Its last event is `Stopped`.
#[tauri::command]
pub async fn voice_conversation_stop(
    window: Window,
    conversations: State<'_, VoiceConversation>,
) -> Result<(), String> {
    conversations.end_in(window.label());
    Ok(())
}

/// Speak a sentence after those before it. Each needs an `id` of its own.
#[tauri::command]
pub fn voice_conversation_say(
    window: Window,
    conversations: State<'_, VoiceConversation>,
    id: u32,
    text: String,
) {
    conversations.tell(|a| a.window == window.label(), |c| c.say(id, text));
}

/// Drop everything there is to say. This or `voice_conversation_resume` has to
/// answer each `Utterance` that is `interrupted`; until then nothing is spoken.
#[tauri::command]
pub fn voice_conversation_hush(window: Window, conversations: State<'_, VoiceConversation>) {
    conversations.tell(|a| a.window == window.label(), Conversation::hush);
}

/// Let the speech carry on that an `Utterance` interrupted.
#[tauri::command]
pub fn voice_conversation_resume(window: Window, conversations: State<'_, VoiceConversation>) {
    conversations.tell(|a| a.window == window.label(), Conversation::resume);
}

/// Hold the conversation while the page plays audio or video (`true`), or let
/// it carry on (`false`). Read-aloud holds it without this.
#[tauri::command]
pub fn voice_conversation_hold(
    window: Window,
    conversations: State<'_, VoiceConversation>,
    hold: bool,
) {
    conversations.tell(
        |a| a.window == window.label(),
        |c| c.hold(HoldSource::Page, hold),
    );
}
