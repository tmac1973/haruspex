//! A spoken conversation: it listens and speaks at the same time, decides
//! when the user's turn is over, stops talking when they talk, and never acts
//! on its own voice. It opens no device. Audio comes in through [`RoomAudio`]
//! and goes out through [`SpeechOutput`].
//!
//! Everything happens on one thread, in the order it arrives, and the
//! microphone's samples are its only clock.

use super::ears::{Cancel, Ears, Frame, HearVoice};
use super::echo::{EchoCanceller, RATE};
use super::events::{ConversationEvent, ConversationStop, EventSink};
use super::listener::{
    Heard, Listener, Piece, Sound, LEAST_VOICED, OPENS, OPENS_OVER_SPEECH, SURE_OVER_SPEECH,
};
use super::segmenter::FRAME;
use super::self_echo::{power, Audible, SelfEcho, Strikes, Voiced, MS};
use super::silence::Silence;
use super::speech::{Made, Speaker, SpeechOutput, Synthesize, Task, SPEECH_RATE};
use super::turn::{TurnJudge, FINISHED};
use super::Detector;
use crate::server_util::BoxFuture;
use crate::wav::{pcm16, wav_from_pcm16};
use log::{info, warn};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use tokio::runtime::Handle;

pub use super::self_echo::EchoMode;

/// A sound takes this long to come back from the speakers until the canceller
/// has had time to find out.
const DELAY_UNKNOWN: i64 = 500;
/// How much sound it needs for that, in ms.
const DELAY_FOUND_AFTER: i64 = 1000;
/// The delay when it finds none and there is no echo, as with headphones.
const DELAY_ON_HEADPHONES: i64 = 100;
/// Speech that has been silent for this long has run dry: its next samples
/// are late.
const RUN_DRY: i64 = 2000 * MS;
/// When taking turns, listening starts this long after the speech.
const TURN_TAIL: i64 = 200 * MS;
/// After a hold, what was playing may still sound in the room this long.
/// Constant listening waits as long.
const HOLD_TAIL: i64 = 400 * MS;
/// A browser that takes the echo out puts a faint noise in its place, which
/// sounds on for about 600 ms after the speech.
const ADDED_NOISE: i64 = 1000 * MS;
/// The most audio that may wait for the conversation, in seconds. What comes
/// after that is dropped.
const MOST_WAITING: u32 = 2;
/// How many frames longer an echo sounds like a voice while nothing takes it out
/// (160 ms).
const RINGS_ON: usize = 10;

/// Writes speech down.
pub trait Transcribe: Send + Sync {
    /// The words in a 16 kHz mono WAV of at most 30 s, or "" when it holds
    /// none. Dropping the future means nobody needs them any more.
    fn transcribe(&self, wav: Vec<u8>) -> BoxFuture<Result<String, String>>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConversationOptions {
    pub echo: EchoMode,
    /// Never listen while speaking.
    pub take_turns: bool,
}

/// Everything a conversation needs from the outside.
pub struct ConversationHost {
    pub transcribe: Arc<dyn Transcribe>,
    pub synthesize: Arc<dyn Synthesize>,
    pub judge: Arc<dyn TurnJudge>,
    pub output: Box<dyn SpeechOutput>,
    pub events: EventSink,
}

/// Who keeps a conversation from listening and speaking. Each has a hold of
/// its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldSource {
    /// The page plays a song or a video.
    Page,
    /// An answer is read aloud outside the conversation.
    ReadAloud,
}

/// Samples, after as many as were `lost` because the conversation fell behind.
#[derive(Debug)]
struct Block {
    samples: Vec<f32>,
    lost: usize,
}

#[derive(Debug)]
enum Input {
    Mic(Block),
    Speakers(Block),
    Playing(u32),
    Played(u32),
    BrokeOff,
    SpeechStopped { latency_ms: i32 },
    Say(u32, String),
    Hush,
    Resume,
    Hold(HoldSource, bool),
    Made(u32, Made),
    Written(u32, Result<String, String>),
    Judged(u32, Result<f32, String>),
    Stop(ConversationStop),
}

/// Keeps one side's audio from piling up.
struct Lane {
    waiting: AtomicUsize,
    lost: AtomicUsize,
    most: usize,
}

impl Lane {
    fn new(rate: u32) -> Arc<Self> {
        Arc::new(Self {
            waiting: AtomicUsize::new(0),
            lost: AtomicUsize::new(0),
            most: (rate * MOST_WAITING) as usize,
        })
    }

    /// The samples as a block, or nothing when too many are waiting.
    fn enter(&self, samples: Vec<f32>) -> Option<Block> {
        let waiting = self.waiting.load(Ordering::Relaxed);
        if waiting > 0 && waiting + samples.len() > self.most {
            self.lost.fetch_add(samples.len(), Ordering::Relaxed);
            return None;
        }
        self.waiting.fetch_add(samples.len(), Ordering::Relaxed);
        let lost = self.lost.swap(0, Ordering::Relaxed);
        Some(Block { samples, lost })
    }

    fn leave(&self, block: &Block) {
        self.waiting
            .fetch_sub(block.samples.len(), Ordering::Relaxed);
    }
}

/// Where the audio goes in, from any thread. Nothing here waits: when the
/// conversation can't keep up, audio is dropped, and it is told how much.
#[derive(Clone)]
pub struct RoomAudio {
    to: Sender<Input>,
    mic: Arc<Lane>,
    speakers: Arc<Lane>,
}

impl RoomAudio {
    /// What the microphone heard, mono, at the rate given to [`room_audio`].
    pub fn mic(&self, samples: Vec<f32>) {
        if let Some(block) = self.mic.enter(samples) {
            self.send(Input::Mic(block));
        }
    }

    /// Everything the speakers are given, silence too, at [`SPEECH_RATE`] and
    /// before the microphone can have heard it. Only with [`EchoMode::Here`].
    pub fn speakers(&self, samples: Vec<f32>) {
        if let Some(block) = self.speakers.enter(samples) {
            self.send(Input::Speakers(block));
        }
    }

    /// The first sample of the sentence `id` is being played, or its first
    /// after a pause.
    pub fn playing(&self, id: u32) {
        self.send(Input::Playing(id));
    }

    /// The last sample of the sentence `id` was played.
    pub fn played(&self, id: u32) {
        self.send(Input::Played(id));
    }

    /// The speakers or the microphone broke off for a moment, as they do on a
    /// busy computer. Only with [`EchoMode::Here`].
    pub fn broke_off(&self) {
        self.send(Input::BrokeOff);
    }

    /// Speech went quiet, by a pause or by itself, `latency_ms` after the
    /// microphone audio sent so far; before it when that is negative. Only
    /// with [`EchoMode::Upstream`], where it has to come each time: until
    /// then, speech counts as audible.
    pub fn speech_stopped(&self, latency_ms: i32) {
        self.send(Input::SpeechStopped { latency_ms });
    }

    /// Whether the last of the microphone's audio was taken, and so all before
    /// it is dealt with.
    #[cfg(test)]
    pub fn mic_is_taken(&self) -> bool {
        self.mic.waiting.load(Ordering::Relaxed) == 0
    }

    fn send(&self, input: Input) {
        // It only fails when the conversation is over.
        let _ = self.to.send(input);
    }
}

/// The other end of a [`RoomAudio`], for [`Conversation::start`].
pub struct RoomAudioEnd {
    to: Sender<Input>,
    from: Receiver<Input>,
    mic: Arc<Lane>,
    speakers: Arc<Lane>,
    mic_rate: u32,
}

/// The way in for a conversation's audio. It is made before the conversation,
/// because the speakers need it and the conversation needs the speakers.
pub fn room_audio(mic_rate: u32) -> (RoomAudio, RoomAudioEnd) {
    let (to, from) = channel();
    let audio = RoomAudio {
        to: to.clone(),
        mic: Lane::new(mic_rate),
        speakers: Lane::new(SPEECH_RATE),
    };
    let end = RoomAudioEnd {
        to,
        from,
        mic: Arc::clone(&audio.mic),
        speakers: Arc::clone(&audio.speakers),
        mic_rate,
    };
    (audio, end)
}

/// A running conversation. It ends when this is dropped.
pub struct Conversation {
    to: Sender<Input>,
}

impl Conversation {
    /// Starts to listen. Its requests run on the Tokio runtime this is called
    /// in.
    pub fn start(
        session: u32,
        options: ConversationOptions,
        host: ConversationHost,
        audio: RoomAudioEnd,
    ) -> Result<Self, String> {
        let runtime = Handle::try_current().map_err(|e| e.to_string())?;
        let to = audio.to.clone();
        std::thread::Builder::new()
            .name("voice-conversation".into())
            .spawn(move || {
                let canceller: Option<Box<dyn Cancel>> = match options.echo {
                    EchoMode::Here => Some(Box::new(EchoCanceller::new())),
                    EchoMode::Upstream => None,
                };
                let detector = || Box::new(Detector::default_boxed());
                let detectors = std::array::from_fn(|_| detector() as Box<dyn HearVoice>);
                let ears = Ears::new(audio.mic_rate, SPEECH_RATE, canceller, detectors);
                let mut engine = Engine::new(session, options, host, ears, audio.to, runtime);
                info!("Voice conversation {session} started: {options:?}");
                engine.start();
                while let Ok(input) = audio.from.recv() {
                    match &input {
                        Input::Mic(block) => audio.mic.leave(block),
                        Input::Speakers(block) => audio.speakers.leave(block),
                        _ => {}
                    }
                    if engine.take(input).is_break() {
                        break;
                    }
                }
                info!("Voice conversation {session} ended");
            })
            .map_err(|e| format!("Couldn't start the conversation: {e}"))?;
        Ok(Self { to })
    }

    /// Speaks a sentence after those before it, as soon as the user isn't
    /// speaking. Each needs an `id` of its own.
    pub fn say(&self, id: u32, text: String) {
        self.send(Input::Say(id, text));
    }

    /// Drops everything there is to say. The next [`say`](Self::say) is heard.
    pub fn hush(&self) {
        self.send(Input::Hush);
    }

    /// Lets the speech carry on that an utterance interrupted.
    pub fn resume(&self) {
        self.send(Input::Resume);
    }

    pub fn hold(&self, source: HoldSource, on: bool) {
        self.send(Input::Hold(source, on));
    }

    /// Ends it. `Stopped` is its last event.
    pub fn stop(&self, reason: ConversationStop) {
        self.send(Input::Stop(reason));
    }

    fn send(&self, input: Input) {
        // It only fails when the conversation is over.
        let _ = self.to.send(input);
    }
}

impl Drop for Conversation {
    fn drop(&mut self) {
        self.stop(ConversationStop::User);
    }
}

/// A piece of an utterance on its way to being words.
struct Writing {
    job: u32,
    text: Option<Result<String, String>>,
    _task: Task,
}

/// Something the user says or said.
struct Utterance {
    seq: u32,
    /// The first voiced frame.
    first: i64,
    opened: i64,
    /// How much speech had been heard by then, in frames.
    opened_clock: u64,
    interrupted: bool,
    voiced: Vec<Voiced>,
    /// What is written down for good.
    written: Vec<Writing>,
    /// The rest, which is written down again when the user goes on.
    latest: Option<Writing>,
    /// The question whether the turn is over, while it is open.
    question: Option<u32>,
    // Known once the turn is over.
    quiet_ms: u32,
    clean: bool,
    /// It came when nothing was playing, so it was surely the user.
    alone: bool,
}

/// What an utterance turned out to be.
enum Verdict {
    NotSpeech,
    Own,
    /// Its own, before the canceller has had an echo to learn from.
    FirstEcho,
    User,
}

struct Engine {
    session: u32,
    mode: EchoMode,
    transcribe: Arc<dyn Transcribe>,
    judge: Arc<dyn TurnJudge>,
    events: EventSink,
    runtime: Handle,
    to_self: Sender<Input>,
    ears: Ears,
    listener: Listener,
    silence: Silence,
    self_echo: SelfEcho,
    strikes: Strikes,
    speaker: Speaker,
    /// The voiced frames that may be the start of an utterance.
    run: Vec<Voiced>,
    open: Option<Utterance>,
    /// Utterances that are over but not all written down, oldest first.
    waiting: VecDeque<Utterance>,
    utterances: u32,
    jobs: u32,
    /// An utterance interrupted the speech, and nobody has said yet whether it
    /// is to carry on.
    unanswered: bool,
    held_by_page: bool,
    held_by_read_aloud: bool,
    /// Nothing is listened to until then.
    deaf_until: i64,
    taking_turns: bool,
    /// The delay that was found before the sound broke off, until the
    /// canceller has proved itself again.
    delay_before: Option<i64>,
    /// How long speech could be heard so far, in frames.
    speech_clock: u64,
    /// When speech last began, or went on after a pause.
    went_on: i64,
    /// With `EchoMode::Upstream`: whether speech has stopped since it last
    /// played, and when.
    stopped: bool,
    stopped_at: Option<i64>,
}

impl Engine {
    fn new(
        session: u32,
        options: ConversationOptions,
        host: ConversationHost,
        ears: Ears,
        to_self: Sender<Input>,
        runtime: Handle,
    ) -> Self {
        let to = to_self.clone();
        let report = Arc::new(move |job, made| {
            let _ = to.send(Input::Made(job, made));
        });
        let speaker = Speaker::new(
            session,
            host.synthesize,
            host.output,
            Arc::clone(&host.events),
            runtime.clone(),
            report,
        );
        Self {
            session,
            mode: options.echo,
            transcribe: host.transcribe,
            judge: host.judge,
            events: host.events,
            runtime,
            to_self,
            ears,
            listener: Listener::default(),
            silence: Silence::new(RATE),
            self_echo: SelfEcho::new(options.echo),
            strikes: Strikes::default(),
            speaker,
            run: Vec::new(),
            open: None,
            waiting: VecDeque::new(),
            utterances: 0,
            jobs: 0,
            unanswered: false,
            held_by_page: false,
            held_by_read_aloud: false,
            deaf_until: 0,
            taking_turns: options.take_turns,
            delay_before: None,
            speech_clock: 0,
            went_on: 0,
            stopped: true,
            stopped_at: None,
        }
    }

    fn start(&self) {
        let session = self.session;
        self.tell(ConversationEvent::Started { session });
        if self.taking_turns {
            self.tell(ConversationEvent::TakingTurns { session });
        }
    }

    fn tell(&self, event: ConversationEvent) {
        (self.events)(event);
    }

    /// Takes what came in; breaks when it was the end.
    fn take(&mut self, input: Input) -> std::ops::ControlFlow<()> {
        match input {
            Input::Mic(block) => self.mic(&block),
            Input::Speakers(block) => self.ears.speakers(&block.samples, block.lost),
            Input::Playing(id) => {
                if self.speaker.playing(id) {
                    self.speech_goes_on();
                }
            }
            Input::Played(id) => self.speaker.played(id),
            Input::BrokeOff => {
                self.delay_before = Some(self.found_delay_ms());
                self.self_echo.doubt();
            }
            Input::SpeechStopped { latency_ms } => {
                self.stopped = true;
                self.stopped_at = Some(self.ears.now() + i64::from(latency_ms) * MS);
            }
            Input::Say(id, text) => self.speaker.say(id, text),
            Input::Hush => {
                self.unanswered = false;
                self.speaker.hush();
            }
            Input::Resume => self.unanswered = false,
            Input::Hold(source, on) => self.hold(source, on),
            Input::Made(job, made) => {
                if self.speaker.made(job, made) && !self.speaker.paused() {
                    self.stopped = false;
                }
            }
            Input::Written(job, text) => self.written(job, text),
            Input::Judged(job, score) => self.judged(job, score),
            Input::Stop(reason) => {
                self.speaker.hush();
                self.tell(ConversationEvent::Stopped {
                    session: self.session,
                    reason,
                });
                return std::ops::ControlFlow::Break(());
            }
        }
        self.settle();
        std::ops::ControlFlow::Continue(())
    }

    /// Speech is being played from now on, so it hasn't stopped yet.
    fn speech_goes_on(&mut self) {
        self.went_on = self.ears.now();
        self.stopped = false;
    }

    /// Brings the speakers in line with everything else, after each change:
    /// they play only when nobody is speaking or waits for an answer.
    fn settle(&mut self) {
        let interrupts = self.speaker.busy() || self.audible().at(self.ears.next_at());
        for utterance in self.open.iter_mut().chain(&mut self.waiting) {
            utterance.interrupted |= interrupts;
        }
        let must_wait =
            self.open.is_some() || !self.waiting.is_empty() || self.unanswered || self.held();
        let pause = must_wait && self.speaker.busy();
        if self.speaker.paused() && !pause && self.speaker.has_given() {
            self.speech_goes_on();
        }
        self.speaker.set_paused(pause);
    }

    /// Until when Haruspex can be heard in the room.
    fn audible(&self) -> Audible {
        let paused = self.speaker.paused();
        match self.mode {
            EchoMode::Here => {
                let last = self.ears.last_sound();
                let since = last.unwrap_or_default().max(self.went_on);
                let dry = self.ears.now() - since >= RUN_DRY;
                let delay = self.echo_delay_ms();
                // With no delay found, there may still be an echo too weak or
                // too late to be told from headphones. After a break the
                // canceller lets the echo through, and it sounds on for longer.
                let broke_off = self.delay_before.is_some() && !self.taking_turns;
                let latest = match self.found_delay_ms() {
                    0 => DELAY_UNKNOWN,
                    _ if broke_off => DELAY_UNKNOWN,
                    _ => delay,
                };
                Audible {
                    going_on: self.speaker.in_sentence() && !paused && !dry,
                    until: last.map(|at| at + delay * MS),
                    unsure: (latest - delay) * MS,
                }
            }
            EchoMode::Upstream => Audible {
                going_on: !self.stopped || (self.speaker.has_given() && !paused),
                until: self.stopped_at,
                unsure: 0,
            },
        }
    }

    /// How long after it was played a sound reaches the microphone.
    fn echo_delay_ms(&self) -> i64 {
        if self.ears.sound_ms() < DELAY_FOUND_AFTER {
            return DELAY_UNKNOWN;
        }
        match self.found_delay_ms() {
            0 if self.self_echo.proven() => DELAY_ON_HEADPHONES,
            0 => DELAY_UNKNOWN,
            found => found,
        }
    }

    /// The delay that the canceller finds, 0 for none. After a break in the
    /// sound it finds one that is too short by the length of the break, until
    /// it works again.
    fn found_delay_ms(&self) -> i64 {
        self.ears.delay_ms().max(self.delay_before.unwrap_or(0))
    }

    fn held(&self) -> bool {
        self.held_by_page || self.held_by_read_aloud
    }

    fn hold(&mut self, source: HoldSource, on: bool) {
        let before = self.held();
        match source {
            HoldSource::Page => self.held_by_page = on,
            HoldSource::ReadAloud => self.held_by_read_aloud = on,
        }
        let held = self.held();
        if held == before {
            return;
        }
        if held {
            self.end_turn(true);
        } else {
            self.deaf_until = self.ears.now() + HOLD_TAIL;
        }
        self.tell(ConversationEvent::Held {
            session: self.session,
            held,
        });
    }

    /// Whether the microphone is ignored now.
    fn deaf(&self) -> bool {
        let at = self.ears.next_at();
        if self.held() || at < self.deaf_until {
            return true;
        }
        self.taking_turns && self.audible_until(TURN_TAIL).at(at)
    }

    /// [`audible`](Self::audible), and for `tail` after the last echo.
    fn audible_until(&self, tail: i64) -> Audible {
        let audible = self.audible();
        let until = audible.until.map(|until| until + audible.unsure + tail);
        Audible { until, ..audible }
    }

    /// Tells the user when the microphone sends no sound at all.
    fn mind_silence(&mut self, frame: &Frame) {
        // What a browser adds would pass for a sound of the microphone's.
        let adds_noise = self.mode == EchoMode::Upstream;
        let unclear = adds_noise && self.audible_until(ADDED_NOISE).at(frame.at);
        if self.held() || frame.lost || unclear {
            self.silence.start_over();
        } else if self.silence.hears(&frame.mic) {
            info!(
                "Voice conversation {}: the microphone sends no sound",
                self.session
            );
            self.tell(ConversationEvent::NoSound {
                session: self.session,
            });
        }
    }

    fn mic(&mut self, block: &Block) {
        if block.lost > 0 {
            warn!("Voice conversation is falling behind; dropped microphone audio");
        }
        self.ears.mic(&block.samples, block.lost);
        loop {
            let deaf = self.deaf();
            let Some(frame) = self.ears.next(deaf) else {
                return;
            };
            self.mind_silence(&frame);
            self.frame(&frame, deaf);
            self.settle();
        }
    }

    fn frame(&mut self, frame: &Frame, deaf: bool) {
        let over_speech = self.audible().at(frame.at);
        self.speech_clock += u64::from(over_speech);

        let heard = !deaf && !frame.lost;
        let clean = power(&frame.clean);
        if heard {
            let nobody_speaks = self.open.is_none();
            self.self_echo
                .learn(&frame.mic, clean, frame.played, nobody_speaks);
            if self.self_echo.proven() {
                self.delay_before = None;
            }
        }
        // This changes only while nobody speaks, or when the sound breaks off,
        // so an utterance hardly ever mixes the two.
        let no_echo = self.self_echo.no_echo();
        let (samples, voice) = if no_echo {
            (&frame.mic, frame.voice.mic)
        } else {
            (&frame.gentle, frame.voice.clean)
        };
        let sound = match (heard, voice) {
            (false, _) => Sound::Dropped,
            (true, true) => Sound::Voice,
            (true, false) => Sound::Quiet,
        };
        if sound == Sound::Voice {
            let voiced = Voiced {
                at: frame.at,
                mic: power(&frame.mic),
                clean,
                sure: no_echo || frame.voice.strict,
            };
            let utterance = self.open.as_mut().map(|u| &mut u.voiced);
            utterance.unwrap_or(&mut self.run).push(voiced);
        } else {
            self.run.clear();
        }

        // A voice that began over speech may be its echo even if the speech
        // has just ended.
        let began = self.run.first().map_or(frame.at, |v| v.at);
        let sure = self.run.iter().filter(|v| v.sure).count();
        let opens = match self.audible().at(began) {
            false => Some(OPENS),
            true if sure >= SURE_OVER_SPEECH => Some(OPENS_OVER_SPEECH),
            true => None,
        };
        match self.listener.push(samples, sound, opens) {
            None => {}
            Some(Heard::Opened) => self.open_utterance(),
            Some(Heard::WentOn) => {
                if let Some(open) = &mut self.open {
                    open.latest = None;
                    open.question = None;
                }
            }
            Some(Heard::Paused) => match self.verdict() {
                Verdict::NotSpeech => self.dismiss(false),
                Verdict::Own => self.dismiss(true),
                Verdict::FirstEcho => self.drop_utterance(true),
                Verdict::User => {
                    self.write_down();
                    self.ask_if_over();
                }
            },
            Some(Heard::StillPaused) => self.ask_if_over(),
            Some(Heard::Full(samples)) => {
                let writing = self.writing(&samples);
                if let Some(open) = &mut self.open {
                    open.written.push(writing);
                }
            }
            Some(Heard::Over { cut }) => self.end_turn(cut),
        }
    }

    fn open_utterance(&mut self) {
        let voiced = std::mem::take(&mut self.run);
        let opened = self.ears.next_at();
        self.utterances += 1;
        let seq = self.utterances;
        self.open = Some(Utterance {
            seq,
            first: voiced.first().map_or(opened, |v| v.at),
            opened,
            opened_clock: self.speech_clock,
            interrupted: false,
            voiced,
            written: Vec::new(),
            latest: None,
            question: None,
            quiet_ms: 0,
            clean: false,
            alone: false,
        });
        self.tell_speaking(seq, true);
    }

    fn tell_speaking(&self, seq: u32, speaking: bool) {
        self.tell(ConversationEvent::UserSpeaking {
            session: self.session,
            seq,
            speaking,
        });
    }

    fn verdict(&mut self) -> Verdict {
        let audible = self.audible();
        let Some(open) = &self.open else {
            return Verdict::NotSpeech;
        };
        let is_speech = open.voiced.len() >= LEAST_VOICED;
        let end = open.voiced.last().map(|v| v.at + FRAME as i64);
        let Some(end) = end.filter(|_| audible.can_be_echo(open.opened)) else {
            return if is_speech {
                Verdict::User
            } else {
                Verdict::NotSpeech
            };
        };
        let no_echo = self.self_echo.no_echo();
        let alike = self.ears.alike(end);
        let is_own = self.self_echo.is_own(&open.voiced, &audible, alike);
        // The canceller let it through: no echo had shown before that it works, or
        // the echo takes another way now.
        let got_past = !is_own
            && (is_speech || no_echo)
            && audible.after(&open.voiced) < LEAST_VOICED + RINGS_ON
            && self
                .self_echo
                .alike(&open.voiced)
                .is_some_and(|least| alike >= least);
        if got_past {
            info!("Voice conversation {}: an echo got past", self.session);
            self.self_echo.doubt();
        }
        match (is_speech, got_past) {
            (false, _) => Verdict::NotSpeech,
            (true, true) if no_echo => Verdict::FirstEcho,
            (true, got_past) if got_past || is_own => Verdict::Own,
            _ => Verdict::User,
        }
    }

    fn job(&mut self) -> u32 {
        self.jobs += 1;
        self.jobs
    }

    fn writing(&mut self, samples: &[f32]) -> Writing {
        let job = self.job();
        let to = self.to_self.clone();
        let work = self.transcribe.transcribe(wav(samples));
        Writing {
            job,
            text: None,
            _task: Task::spawn(&self.runtime, work, move |text| {
                let _ = to.send(Input::Written(job, text));
            }),
        }
    }

    /// Writes down what was said since the last piece that was kept.
    fn write_down(&mut self) {
        let Some(Piece { samples, kept }) = self.listener.piece() else {
            return;
        };
        let writing = self.writing(&samples);
        let Some(open) = &mut self.open else {
            return;
        };
        if kept {
            open.written.push(writing);
        } else {
            open.latest = Some(writing);
        }
    }

    /// Has the turn detector look at the pause, on a thread that may wait.
    fn ask_if_over(&mut self) {
        let job = self.job();
        let Some(open) = &mut self.open else {
            return;
        };
        open.question = Some(job);
        let audio = self.listener.for_judging();
        let judge = Arc::clone(&self.judge);
        let to = self.to_self.clone();
        self.runtime.spawn_blocking(move || {
            // A panic must not leave the turn without an answer.
            let ask = std::panic::AssertUnwindSafe(|| judge.finished(&audio));
            let score = std::panic::catch_unwind(ask);
            let failed = |_| Err("The turn detector stopped unexpectedly".into());
            let _ = to.send(Input::Judged(job, score.unwrap_or_else(failed)));
        });
    }

    fn judged(&mut self, job: u32, score: Result<f32, String>) {
        let Some(open) = self.open.as_mut().filter(|o| o.question == Some(job)) else {
            return;
        };
        open.question = None;
        if let Err(e) = &score {
            warn!("{e}");
        }
        if score.is_ok_and(|score| score >= FINISHED) && !open.trails_off() {
            self.end_turn(false);
        } else {
            self.listener.not_over();
        }
    }

    /// The user's turn is over; `cut` when they may have had more to say.
    fn end_turn(&mut self, cut: bool) {
        match self.verdict() {
            Verdict::NotSpeech => return self.dismiss(false),
            Verdict::Own => return self.dismiss(true),
            Verdict::FirstEcho => return self.drop_utterance(true),
            Verdict::User => {}
        }
        if self.strike(false) {
            // It is one echo too many, whatever it sounded like.
            return self.take_turns(true);
        }
        if self.open.as_ref().is_some_and(|o| o.latest.is_none()) {
            self.write_down();
        }
        let clean = self.listener.clean() && !cut;
        self.listener.close(false);
        let audible = self.audible();
        let Some(mut said) = self.open.take() else {
            return;
        };
        said.quiet_ms = audible.quiet_ms(said.first);
        said.clean = clean;
        said.alone = !audible.can_be_echo(said.opened);
        said.question = None;
        self.tell_speaking(said.seq, false);
        self.waiting.push_back(said);
        self.deliver();
    }

    /// Notes that an utterance ended with the speech it came over. Returns
    /// true when that has happened too often.
    fn strike(&mut self, own: bool) -> bool {
        let Some(open) = &self.open else {
            return false;
        };
        let audible = self.audible();
        let short = audible.can_be_echo(open.opened) && audible.after(&open.voiced) < LEAST_VOICED;
        let judged = open.voiced.len() >= LEAST_VOICED;
        short && !self.taking_turns && self.strikes.note(open.opened_clock, judged, own)
    }

    fn dismiss(&mut self, own: bool) {
        if self.strike(own) {
            self.take_turns(own);
        } else {
            self.drop_utterance(own);
        }
    }

    /// Dismisses the utterance that showed that echo can't be cancelled, and
    /// listens only between speech from now on.
    fn take_turns(&mut self, own: bool) {
        self.drop_utterance(own);
        self.taking_turns = true;
        info!("Voice conversation {} takes turns now", self.session);
        self.tell(ConversationEvent::TakingTurns {
            session: self.session,
        });
    }

    fn drop_utterance(&mut self, own: bool) {
        let Some(open) = self.open.take() else {
            return;
        };
        // What came over speech may be an echo, and doesn't belong in front of
        // what the user says next.
        self.listener.close(!open.interrupted);
        self.tell_speaking(open.seq, false);
        self.tell_dismissed(open.seq, own, false);
    }

    fn tell_dismissed(&self, seq: u32, own: bool, failed: bool) {
        self.tell(ConversationEvent::Dismissed {
            session: self.session,
            seq,
            own,
            failed,
        });
    }

    fn written(&mut self, job: u32, text: Result<String, String>) {
        let mut all = self.open.iter_mut().chain(&mut self.waiting);
        let writing = all.find_map(|utterance| {
            let latest = &mut utterance.latest;
            utterance
                .written
                .iter_mut()
                .chain(latest)
                .find(|w| w.job == job)
        });
        if let Some(writing) = writing {
            writing.text = Some(text);
            self.deliver();
        }
    }

    /// Hands out every utterance that is written down, in the order they were
    /// said.
    fn deliver(&mut self) {
        while let Some(text) = self.waiting.front().and_then(Utterance::text) {
            let Some(said) = self.waiting.pop_front() else {
                return;
            };
            match text {
                Err(message) => {
                    self.tell(ConversationEvent::Error {
                        session: self.session,
                        message,
                        id: None,
                    });
                    self.tell_dismissed(said.seq, false, true);
                }
                Ok(text) if text.is_empty() => self.tell_dismissed(said.seq, false, false),
                Ok(text) => {
                    if said.alone {
                        self.self_echo.learn_voice(&said.voiced);
                    }
                    self.unanswered |= said.interrupted;
                    self.tell(ConversationEvent::Utterance {
                        session: self.session,
                        seq: said.seq,
                        text,
                        interrupted: said.interrupted,
                        quiet_ms: said.quiet_ms,
                        clean: said.clean,
                    });
                }
            }
        }
    }
}

impl Utterance {
    /// Whether what is written down so far stops in the middle of a sentence:
    /// the speech models put dots there. At the first look at a pause it is
    /// mostly not written down yet.
    fn trails_off(&self) -> bool {
        let text = self.latest.as_ref().and_then(|w| w.text.as_ref());
        let Some(Ok(text)) = text else {
            return false;
        };
        let text = text.trim_end();
        text.ends_with("...") || text.ends_with('…')
    }

    /// Its words, once every piece is written down, or why one couldn't be.
    fn text(&self) -> Option<Result<String, String>> {
        let mut words = Vec::new();
        let mut failed = None;
        for writing in self.written.iter().chain(&self.latest) {
            match writing.text.as_ref()? {
                Ok(text) => words.push(text.trim()),
                Err(message) => failed = Some(message),
            }
        }
        words.retain(|w| !w.is_empty());
        Some(match failed {
            Some(message) => Err(message.clone()),
            None => Ok(words.join(" ")),
        })
    }
}

/// 16 kHz samples as a 16-bit WAV.
fn wav(samples: &[f32]) -> Vec<u8> {
    wav_from_pcm16(&pcm16(samples), RATE)
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
