//! The speaking half of a conversation: sentences wait in line, are made into
//! sound one at a time, and go to the speakers.

use super::ears::SILENCE;
use super::events::{ConversationEvent, EventSink};
use crate::server_util::BoxFuture;
use futures_util::FutureExt;
use std::collections::VecDeque;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use tokio::runtime::Handle;
use tokio::task::JoinHandle;

/// The rate speech is made and played at. Kokoro and Pocket TTS both give it.
pub const SPEECH_RATE: u32 = 24_000;
/// The most silence left between two sentences (200 ms).
const PAUSE: usize = SPEECH_RATE as usize / 5;

/// Takes the samples of a sentence as they are made.
pub type SampleSink = Box<dyn FnMut(Vec<f32>) + Send>;

/// Makes speech.
pub trait Synthesize: Send + Sync {
    /// Speaks `text`, giving mono samples at [`SPEECH_RATE`] to `on` as they
    /// come. Dropping the future stops it.
    fn stream(&self, text: String, on: SampleSink) -> BoxFuture<Result<(), String>>;
}

/// Plays speech, in the order it is given. Nothing here may wait.
///
/// Whoever implements it tells [`RoomAudio`](super::engine::RoomAudio) what
/// becomes of it, among the audio and in order: `playing` when the first
/// sample of a sentence is played, and `played` after its last one.
pub trait SpeechOutput: Send {
    /// More of the sentence `id`.
    fn play(&mut self, id: u32, samples: Vec<f32>);
    /// Nothing more comes of the sentence `id`.
    fn end(&mut self, id: u32);
    fn pause(&mut self);
    fn resume(&mut self);
    /// Drops everything that hasn't been played. It stays paused if it was.
    fn clear(&mut self);
}

/// Something under way elsewhere, which ends when this is dropped.
pub struct Task(JoinHandle<()>);

impl Task {
    /// Runs `work` and reports how it went, even when it panics.
    pub fn spawn<T: 'static>(
        runtime: &Handle,
        work: BoxFuture<Result<T, String>>,
        report: impl FnOnce(Result<T, String>) + Send + 'static,
    ) -> Self {
        Self(runtime.spawn(async move {
            let done = AssertUnwindSafe(work).catch_unwind().await;
            report(done.unwrap_or_else(|_| Err("It stopped unexpectedly".into())));
        }))
    }
}

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// What comes back from making a sentence.
#[derive(Debug)]
pub enum Made {
    Samples(Vec<f32>),
    Done(Result<(), String>),
}

/// The sentence being made.
struct Making {
    /// Tells its samples from those of one that was stopped.
    job: u32,
    id: u32,
    /// Silence that more sound may follow.
    held_back: Vec<f32>,
    has_sound: bool,
    _task: Task,
}

/// A sentence the speakers have, at least in part.
struct Given {
    id: u32,
    playing: bool,
    failed: bool,
}

type Report = Arc<dyn Fn(u32, Made) + Send + Sync>;

pub struct Speaker {
    session: u32,
    synthesize: Arc<dyn Synthesize>,
    output: Box<dyn SpeechOutput>,
    events: EventSink,
    runtime: Handle,
    /// Brings what is made back here, through [`Speaker::made`].
    report: Report,
    waiting: VecDeque<(u32, String)>,
    making: Option<Making>,
    given: VecDeque<Given>,
    /// Silence from the end of the last sentence, played only if another
    /// follows it.
    pause: usize,
    jobs: u32,
    paused: bool,
}

impl Speaker {
    pub fn new(
        session: u32,
        synthesize: Arc<dyn Synthesize>,
        output: Box<dyn SpeechOutput>,
        events: EventSink,
        runtime: Handle,
        report: Report,
    ) -> Self {
        Self {
            session,
            synthesize,
            output,
            events,
            runtime,
            report,
            waiting: VecDeque::new(),
            making: None,
            given: VecDeque::new(),
            pause: 0,
            jobs: 0,
            paused: false,
        }
    }

    pub fn say(&mut self, id: u32, text: String) {
        self.waiting.push_back((id, text));
        self.make_next();
    }

    /// Drops everything there is to say.
    pub fn hush(&mut self) {
        if !self.busy() {
            return;
        }
        self.waiting.clear();
        self.making = None;
        self.given.clear();
        self.pause = 0;
        self.output.clear();
        self.tell_if_idle();
    }

    /// Whether anything is left to say, heard in part or not at all.
    pub fn busy(&self) -> bool {
        !self.waiting.is_empty() || self.making.is_some() || !self.given.is_empty()
    }

    /// Whether the speakers have anything left to play.
    pub fn has_given(&self) -> bool {
        !self.given.is_empty()
    }

    /// Whether they are in the middle of a sentence, paused or not.
    pub fn in_sentence(&self) -> bool {
        self.given.front().is_some_and(|g| g.playing)
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    pub fn set_paused(&mut self, paused: bool) {
        if paused == self.paused {
            return;
        }
        self.paused = paused;
        if paused {
            self.output.pause();
        } else {
            self.output.resume();
        }
    }

    fn make_next(&mut self) {
        if self.making.is_some() {
            return;
        }
        let Some((id, text)) = self.waiting.pop_front() else {
            return;
        };
        self.jobs += 1;
        let job = self.jobs;
        let samples = Arc::clone(&self.report);
        let done = Arc::clone(&self.report);
        let work = self.synthesize.stream(
            text,
            Box::new(move |chunk| samples(job, Made::Samples(chunk))),
        );
        self.making = Some(Making {
            job,
            id,
            held_back: Vec::new(),
            has_sound: false,
            _task: Task::spawn(&self.runtime, work, move |r| done(job, Made::Done(r))),
        });
    }

    /// Takes what came of `job`. Returns whether the speakers got anything.
    pub fn made(&mut self, job: u32, made: Made) -> bool {
        if self.making.as_ref().is_none_or(|m| m.job != job) {
            return false;
        }
        match made {
            Made::Samples(samples) => self.give(samples),
            Made::Done(result) => {
                self.finish(result);
                false
            }
        }
    }

    /// Plays what came of the sentence being made, but not the silence at its
    /// end, since nothing may follow it.
    fn give(&mut self, samples: Vec<f32>) -> bool {
        let Some(making) = &mut self.making else {
            return false;
        };
        making.held_back.extend(samples);
        let is_sound = |s: &f32| s.abs() >= SILENCE;
        let Some(last) = making.held_back.iter().rposition(is_sound) else {
            return false;
        };
        let silence = making.held_back.split_off(last + 1);
        let mut samples = std::mem::replace(&mut making.held_back, silence);
        if !making.has_sound {
            making.has_sound = true;
            if !self.given.is_empty() {
                samples.splice(..0, std::iter::repeat_n(0.0, self.pause));
            }
            self.given.push_back(Given {
                id: making.id,
                playing: false,
                failed: false,
            });
        }
        self.output.play(making.id, samples);
        true
    }

    fn finish(&mut self, mut result: Result<(), String>) {
        let Some(made) = self.making.take() else {
            return;
        };
        if made.has_sound {
            self.pause = made.held_back.len().min(PAUSE);
            self.output.end(made.id);
        } else if result.is_ok() {
            // A sentence nobody could hear must not pass for a spoken one.
            result = Err("The voice made no sound".into());
        }
        if let Err(message) = result {
            if let Some(given) = self.given.back_mut().filter(|_| made.has_sound) {
                given.failed = true;
            }
            (self.events)(ConversationEvent::Error {
                session: self.session,
                message,
                id: Some(made.id),
            });
        }
        self.make_next();
        self.tell_if_idle();
    }

    /// The speakers began, or went on with, the sentence `id`. Returns false
    /// for one that was dropped.
    pub fn playing(&mut self, id: u32) -> bool {
        let Some(given) = self.given.iter_mut().find(|g| g.id == id) else {
            return false;
        };
        if !std::mem::replace(&mut given.playing, true) {
            (self.events)(ConversationEvent::Speaking {
                session: self.session,
                id,
            });
        }
        true
    }

    /// The speakers came to the end of the sentence `id`.
    pub fn played(&mut self, id: u32) {
        // It can't end without having begun.
        if !self.playing(id) {
            return;
        }
        let Some(at) = self.given.iter().position(|g| g.id == id) else {
            return;
        };
        if self.given.remove(at).is_some_and(|given| !given.failed) {
            (self.events)(ConversationEvent::Spoken {
                session: self.session,
                id,
            });
        }
        self.tell_if_idle();
    }

    fn tell_if_idle(&self) {
        if !self.busy() {
            (self.events)(ConversationEvent::SpeechIdle {
                session: self.session,
            });
        }
    }
}
