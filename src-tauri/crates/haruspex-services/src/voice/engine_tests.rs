//! The engine in a room made of numbers. Each 10 ms, the fake speakers play,
//! their echo reaches the fake microphone some time later, and a person may
//! speak. A sound is only a level here, and a word is a level of its own, so
//! the fake speech model can tell which words it was given.

use super::super::echo::{self, Cleaned};
use super::super::segmenter::FRAME;
use super::super::speech::SampleSink;
use super::super::test_room::{self, loudness, recognise, SECOND};
use super::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Condvar, Mutex};
use std::time::Duration;
use tokio::sync::watch;

const SESSION: u32 = 7;
/// Milliseconds in a step of the room.
const STEP: usize = 10;
/// How loud a sentence leaves the speakers.
const SPEECH: f32 = 0.3;
const ROOM_NOISE: f32 = 0.0005;
/// Milliseconds in a frame.
const FRAME_MS: u32 = 16;

/// The level of the word `a`, `b`, up to `j`.
fn word(letter: char) -> f32 {
    0.05 + 0.01 * (letter as u8 - b'a') as f32
}

/// Noise of exactly this level, so that it is never like the speech.
fn samples<const N: usize>(level: f32, noise: &mut test_room::Noise) -> [f32; N] {
    std::array::from_fn(|_| level.copysign(noise.next()))
}

/// Reads the words out of a WAV. Sound that is no word is an echo, which the
/// speech models write down as something short.
fn read_words(wav: &[u8]) -> String {
    let pcm = test_room::samples(wav);
    let mut words: Vec<char> = vec![];
    let mut run = (' ', 0);
    let mut sound = false;
    for frame in pcm.as_chunks::<FRAME>().0 {
        let level = power(frame).sqrt();
        sound |= level > 0.012;
        let nearest = ((level - 0.05) / 0.01).round().clamp(0.0, 9.0);
        let letter = (b'a' + nearest as u8) as char;
        let letter = if (level - word(letter)).abs() < 0.002 {
            letter
        } else {
            ' '
        };
        run = (letter, if run.0 == letter { run.1 + 1 } else { 1 });
        if letter != ' ' && run.1 == 3 {
            words.push(letter);
        }
    }
    if words.is_empty() && sound {
        return "Okay.".into();
    }
    words.dedup();
    words.into_iter().collect()
}

/// Writes down what it hears at once, unless it is closed.
struct FakeSpeechModel {
    open: watch::Sender<bool>,
    fails: Mutex<bool>,
    read: fn(&[u8]) -> String,
    /// What it writes after the words.
    ending: Mutex<&'static str>,
    longest_ms: AtomicUsize,
}

impl Transcribe for Arc<FakeSpeechModel> {
    fn transcribe(&self, wav: Vec<u8>) -> BoxFuture<Result<String, String>> {
        let ms = wav.len() / 32;
        self.longest_ms.fetch_max(ms, Ordering::Relaxed);
        let me = Arc::clone(self);
        let mut open = self.open.subscribe();
        Box::pin(async move {
            open.wait_for(|open| *open).await.unwrap();
            if *me.fails.lock().unwrap() {
                return Err("out of memory".into());
            }
            Ok((me.read)(&wav) + *me.ending.lock().unwrap())
        })
    }
}

/// Says that every turn is over, unless told otherwise.
struct FakeJudge {
    score: Mutex<Result<f32, String>>,
    closed: Mutex<bool>,
    opened: Condvar,
    asked: AtomicUsize,
}

impl TurnJudge for FakeJudge {
    fn finished(&self, audio: &[f32]) -> Result<f32, String> {
        assert!(audio.len() <= 8 * RATE as usize);
        self.asked.fetch_add(1, Ordering::Relaxed);
        let closed = self.closed.lock().unwrap();
        drop(self.opened.wait_while(closed, |closed| *closed).unwrap());
        self.score.lock().unwrap().clone()
    }
}

/// Speaks a script: `300` is 300 ms of sound and `_300` as much silence. At
/// `...` it goes on forever, and at `!` it fails.
#[derive(Default)]
struct FakeVoice {
    /// How many of its streams are under way.
    under_way: Arc<AtomicUsize>,
}

struct UnderWay(Arc<AtomicUsize>);

impl Drop for UnderWay {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Synthesize for Arc<FakeVoice> {
    fn stream(&self, text: String, mut on: SampleSink) -> BoxFuture<Result<(), String>> {
        self.under_way.fetch_add(1, Ordering::Relaxed);
        let under_way = UnderWay(Arc::clone(&self.under_way));
        Box::pin(async move {
            let _under_way = under_way;
            for part in text.split_whitespace() {
                let (level, ms) = match part.strip_prefix('_') {
                    Some(ms) => (0.0, ms),
                    None => (SPEECH, part),
                };
                match ms {
                    "..." => std::future::pending().await,
                    "!" => return Err("the voice broke".into()),
                    ms => {
                        let mut left = ms.parse::<usize>().unwrap() * 24;
                        while left > 0 {
                            let some = left.min(2000);
                            on(vec![level; some]);
                            left -= some;
                        }
                    }
                }
            }
            Ok(())
        })
    }
}

struct Sentence {
    id: u32,
    left: VecDeque<f32>,
    ended: bool,
    told: bool,
}

#[derive(Default)]
struct Speakers {
    sentences: VecDeque<Sentence>,
    paused: bool,
    calls: Vec<&'static str>,
}

#[derive(Debug, PartialEq)]
enum Mark {
    Playing(u32),
    Played(u32),
}

impl Speakers {
    /// The next `n` samples, and what became of the sentences in them.
    fn play(&mut self, n: usize) -> (Vec<f32>, Vec<Mark>) {
        let mut out = vec![0.0; n];
        let mut marks = vec![];
        let mut at = 0;
        while at < n && !self.paused {
            let Some(sentence) = self.sentences.front_mut() else {
                break;
            };
            if let Some(sample) = sentence.left.pop_front() {
                if !std::mem::replace(&mut sentence.told, true) {
                    marks.push(Mark::Playing(sentence.id));
                }
                out[at] = sample;
                at += 1;
            }
            if sentence.left.is_empty() {
                if !sentence.ended {
                    break;
                }
                marks.push(Mark::Played(sentence.id));
                self.sentences.pop_front();
            }
        }
        (out, marks)
    }
}

struct FakeOutput(Arc<Mutex<Speakers>>);

impl SpeechOutput for FakeOutput {
    fn play(&mut self, id: u32, samples: Vec<f32>) {
        let mut speakers = self.0.lock().unwrap();
        match speakers.sentences.back_mut().filter(|s| s.id == id) {
            Some(sentence) => sentence.left.extend(samples),
            None => speakers.sentences.push_back(Sentence {
                id,
                left: samples.into(),
                ended: false,
                told: false,
            }),
        }
    }
    fn end(&mut self, id: u32) {
        let mut speakers = self.0.lock().unwrap();
        let sentence = speakers.sentences.iter_mut().find(|s| s.id == id);
        sentence.unwrap().ended = true;
    }
    fn pause(&mut self) {
        let mut speakers = self.0.lock().unwrap();
        speakers.paused = true;
        speakers.calls.push("pause");
    }
    fn resume(&mut self) {
        let mut speakers = self.0.lock().unwrap();
        speakers.paused = false;
        speakers.calls.push("resume");
        if let Some(sentence) = speakers.sentences.front_mut() {
            sentence.told = false;
        }
    }
    fn clear(&mut self) {
        let mut speakers = self.0.lock().unwrap();
        speakers.sentences.clear();
        speakers.calls.push("clear");
    }
}

/// Gives back what the room says is left.
struct FakeCanceller {
    clean: Rc<RefCell<VecDeque<f32>>>,
    /// Whether the strict canceller leaves nothing.
    unsure: Rc<Cell<bool>>,
    delay_ms: Rc<Cell<i64>>,
}

impl Cancel for FakeCanceller {
    fn render(&mut self, _: &[f32]) {}
    fn capture(&mut self, _: &[f32; echo::FRAME]) -> Cleaned {
        let mut clean = self.clean.borrow_mut();
        let mut left = Cleaned::same(std::array::from_fn(|_| clean.pop_front().unwrap()));
        if self.unsure.get() {
            left.strict = [0.0; echo::FRAME];
        }
        left
    }
    fn delay_ms(&self) -> i64 {
        self.delay_ms.get()
    }
}

struct Loud;

impl HearVoice for Loud {
    fn voice(&mut self, frame: &[f32; FRAME]) -> bool {
        power(frame) > 1e-4
    }
    fn reset(&mut self) {}
}

struct Room {
    engine: Engine,
    from: Receiver<Input>,
    runtime: tokio::runtime::Runtime,
    events: Arc<Mutex<Vec<ConversationEvent>>>,
    speakers: Arc<Mutex<Speakers>>,
    model: Arc<FakeSpeechModel>,
    judge: Arc<FakeJudge>,
    voice: Arc<FakeVoice>,
    clean: Rc<RefCell<VecDeque<f32>>>,
    unsure: Rc<Cell<bool>>,
    found_delay: Rc<Cell<i64>>,
    /// Echo that is on its way to the microphone, one level per step.
    in_the_air: VecDeque<f32>,
    /// How much of the speech reaches the microphone.
    echo: f32,
    /// How much of that the canceller leaves.
    left: f32,
    /// How much of the person it leaves.
    kept: f32,
    /// Upstream: how long the page takes to say that speech has stopped.
    says_stopped_after: usize,
    stopped_ago: Option<usize>,
    was_sounding: bool,
    /// The microphone gives only zeros.
    muted: bool,
    /// Upstream: how long the browser still adds its own noise to them.
    adds_noise: usize,
    noise: test_room::Noise,
    /// Milliseconds since the start.
    now: usize,
}

impl Room {
    /// An ordinary desk: the echo takes 100 ms, and the canceller takes nearly
    /// all of it out.
    fn new() -> Self {
        Self::with(EchoMode::Here, false)
    }

    fn with(echo: EchoMode, take_turns: bool) -> Self {
        let clean = Rc::default();
        let unsure = Rc::default();
        let found_delay = Rc::new(Cell::new(0));
        let canceller: Option<Box<dyn Cancel>> = match echo {
            EchoMode::Here => Some(Box::new(FakeCanceller {
                clean: Rc::clone(&clean),
                unsure: Rc::clone(&unsure),
                delay_ms: Rc::clone(&found_delay),
            })),
            EchoMode::Upstream => None,
        };
        let ears = Ears::new(
            RATE,
            SPEECH_RATE,
            canceller,
            std::array::from_fn(|_| Box::new(Loud) as _),
        );
        let options = ConversationOptions { echo, take_turns };
        let mut room = Self::build(options, ears, read_words);
        room.clean = clean;
        room.unsure = unsure;
        room.found_delay = found_delay;
        room.delay(100);
        room.quiet(1000);
        room
    }

    /// A room with other ears, where nothing has happened yet.
    fn build(options: ConversationOptions, ears: Ears, read: fn(&[u8]) -> String) -> Self {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let (to, from) = channel();
        let events: Arc<Mutex<Vec<ConversationEvent>>> = Arc::default();
        let speakers: Arc<Mutex<Speakers>> = Arc::default();
        let model = Arc::new(FakeSpeechModel {
            open: watch::channel(true).0,
            fails: Mutex::new(false),
            read,
            ending: Mutex::new(""),
            longest_ms: AtomicUsize::new(0),
        });
        let judge = Arc::new(FakeJudge {
            score: Mutex::new(Ok(1.0)),
            closed: Mutex::new(false),
            opened: Condvar::new(),
            asked: AtomicUsize::new(0),
        });
        let voice = Arc::new(FakeVoice::default());
        let sink = Arc::clone(&events);
        let host = ConversationHost {
            transcribe: Arc::new(Arc::clone(&model)),
            synthesize: Arc::new(Arc::clone(&voice)),
            judge: Arc::clone(&judge) as Arc<dyn TurnJudge>,
            output: Box::new(FakeOutput(Arc::clone(&speakers))),
            events: Arc::new(move |event| sink.lock().unwrap().push(event)),
        };
        let handle = runtime.handle().clone();
        let engine = Engine::new(SESSION, options, host, ears, to, handle);
        engine.start();
        Self {
            engine,
            from,
            runtime,
            events,
            speakers,
            model,
            judge,
            voice,
            clean: Rc::default(),
            unsure: Rc::default(),
            found_delay: Rc::default(),
            in_the_air: VecDeque::new(),
            echo: 0.3,
            left: 0.01,
            kept: 0.9999,
            says_stopped_after: 0,
            stopped_ago: None,
            was_sounding: false,
            muted: false,
            adds_noise: 0,
            noise: test_room::Noise(1226),
            now: 0,
        }
    }

    /// The echo takes `ms` from now on, and the canceller knows it.
    fn delay(&mut self, ms: usize) {
        self.in_the_air.resize(ms / STEP, 0.0);
        self.found_delay.set(ms as i64);
    }

    /// Nothing of the speech reaches the microphone.
    fn headphones(&mut self) {
        self.delay(0);
        self.echo = 0.0;
    }

    fn give(&mut self, input: Input) {
        assert!(self.engine.take(input).is_continue());
        self.answers();
    }

    /// Lets everything the engine asked for come back.
    fn answers(&mut self) {
        loop {
            self.runtime.block_on(async {
                for _ in 0..12 {
                    tokio::task::yield_now().await;
                }
            });
            let asked = self
                .engine
                .open
                .as_ref()
                .is_some_and(|o| o.question.is_some());
            let input = if asked && !*self.judge.closed.lock().unwrap() {
                self.from.recv_timeout(Duration::from_secs(20)).unwrap()
            } else if let Ok(input) = self.from.try_recv() {
                input
            } else {
                return;
            };
            assert!(self.engine.take(input).is_continue());
        }
    }

    fn step(&mut self, person: f32) {
        let (played, marks) = self.speakers.lock().unwrap().play(24 * STEP);
        let level = played.iter().fold(0.0f32, |most, s| most.max(*s));
        for mark in marks {
            self.give(match mark {
                Mark::Playing(id) => Input::Playing(id),
                Mark::Played(id) => Input::Played(id),
            });
        }
        self.in_the_air.push_back(level * self.echo);
        let echo = self.in_the_air.pop_front().unwrap();
        let sum = |a: f32, b: f32| (a * a + b * b + ROOM_NOISE * ROOM_NOISE).sqrt();
        let mic = sum(echo, person);
        let clean = sum(echo * self.left, person * self.kept);

        let heard = match self.engine.mode {
            EchoMode::Here => {
                let block = Block {
                    samples: played,
                    lost: 0,
                };
                self.give(Input::Speakers(block));
                let clean = samples::<{ 16 * STEP }>(clean, &mut self.noise);
                self.clean.borrow_mut().extend(clean);
                mic
            }
            EchoMode::Upstream => {
                self.tell_when_stopped(level > 0.0);
                let left = self.adds_noise.saturating_sub(STEP);
                self.adds_noise = if level > 0.0 { 600 } else { left };
                clean
            }
        };
        let heard = match (self.muted, self.adds_noise) {
            (false, _) => heard,
            (true, 0) => 0.0,
            (true, _) => ROOM_NOISE,
        };
        let samples = samples::<{ 16 * STEP }>(heard, &mut self.noise).to_vec();
        self.give(Input::Mic(Block { samples, lost: 0 }));
        self.now += STEP;
    }

    /// What a page does, among the microphone's audio.
    fn tell_when_stopped(&mut self, sounding: bool) {
        if self.was_sounding && !sounding {
            self.stopped_ago = Some(0);
        } else if sounding {
            self.stopped_ago = None;
        }
        self.was_sounding = sounding;
        if let Some(ago) = self.stopped_ago {
            if ago >= self.says_stopped_after {
                let latency_ms = (self.in_the_air.len() * STEP) as i32 - ago as i32;
                self.give(Input::SpeechStopped { latency_ms });
                self.stopped_ago = None;
            } else {
                self.stopped_ago = Some(ago + STEP);
            }
        }
    }

    /// Somebody makes a sound this loud for `ms`.
    fn sound(&mut self, ms: usize, level: f32) {
        for _ in 0..ms / STEP {
            self.step(level);
        }
    }

    fn quiet(&mut self, ms: usize) {
        self.sound(ms, 0.0);
    }

    /// Says one word after another, `ms` each.
    fn say(&mut self, words: &str, ms: usize) {
        for letter in words.chars() {
            self.sound(ms, word(letter));
        }
    }

    /// Haruspex is to say something, in [`FakeVoice`]'s script.
    fn speak(&mut self, id: u32, script: &str) {
        self.give(Input::Say(id, script.into()));
    }

    /// The canceller lets the echo through for `ms`.
    fn leak(&mut self, ms: usize) {
        let left = std::mem::replace(&mut self.left, 0.4);
        self.quiet(ms);
        self.left = left;
    }

    /// Steps until `done`, and says how many ms that took.
    fn until(&mut self, person: f32, mut done: impl FnMut(&Self) -> bool) -> usize {
        let start = self.now;
        while !done(self) {
            assert!(self.now - start < 30_000, "it never came: {:?}", self.log());
            self.step(person);
        }
        self.now - start
    }

    /// The events since the last call, in short.
    fn log(&mut self) -> Vec<String> {
        let events = std::mem::take(&mut *self.events.lock().unwrap());
        events.iter().map(short).collect()
    }

    /// The same without when the user was speaking.
    fn results(&mut self) -> Vec<String> {
        let mut log = self.log();
        log.retain(|e| !e.starts_with("user "));
        log
    }

    fn is_paused(&self) -> bool {
        self.speakers.lock().unwrap().paused
    }

    fn calls(&self) -> Vec<&'static str> {
        std::mem::take(&mut self.speakers.lock().unwrap().calls)
    }

    fn sounding(&self) -> bool {
        let speakers = self.speakers.lock().unwrap();
        !speakers.paused && !speakers.sentences.is_empty()
    }

    fn judge_says(&self, score: Result<f32, String>) {
        *self.judge.score.lock().unwrap() = score;
    }

    /// The last utterance's `quiet_ms`, `clean` and `interrupted`.
    fn last_utterance(&self) -> (u32, bool, bool) {
        let events = self.events.lock().unwrap();
        let facts = events.iter().rev().find_map(|e| match e {
            ConversationEvent::Utterance {
                quiet_ms,
                clean,
                interrupted,
                ..
            } => Some((*quiet_ms, *clean, *interrupted)),
            _ => None,
        });
        facts.unwrap_or_else(|| panic!("no utterance in {events:?}"))
    }
}

fn short(event: &ConversationEvent) -> String {
    use ConversationEvent::*;
    match event {
        Started { session } => {
            assert_eq!(*session, SESSION);
            "started".into()
        }
        UserSpeaking { speaking, .. } => {
            format!("user {}", if *speaking { "speaks" } else { "stops" })
        }
        Utterance {
            text, interrupted, ..
        } => format!("{text}{}", if *interrupted { " (interrupts)" } else { "" }),
        Dismissed { own: true, .. } => "own voice".into(),
        Dismissed { failed: true, .. } => "not written down".into(),
        Dismissed { .. } => "no speech".into(),
        Speaking { id, .. } => format!("{id} begins"),
        Spoken { id, .. } => format!("{id} ends"),
        SpeechIdle { .. } => "idle".into(),
        Held { held, .. } => if *held { "held" } else { "released" }.into(),
        TakingTurns { .. } => "takes turns".into(),
        NoSound { .. } => "no sound".into(),
        Notice { message, .. } => format!("notice: {message}"),
        Error { message, id, .. } => format!("error {id:?}: {message}"),
        Stopped { reason, .. } => format!("stopped: {reason:?}"),
    }
}

/// A room where a long reply has been playing for `ms`.
fn during_a_reply(ms: usize) -> Room {
    let mut room = Room::new();
    room.speak(1, "300000");
    room.quiet(ms);
    assert_eq!(room.log(), ["started", "1 begins"]);
    room
}

// The user's turn.

#[test]
fn finished_speech_is_sent_after_one_check() {
    let mut room = Room::new();
    room.say("abc", 200);
    let ms = room.until(0.0, |r| {
        !r.engine.waiting.is_empty() || r.engine.open.is_none()
    });
    assert!(ms <= 240, "{ms} ms");
    let log = room.log();
    assert_eq!(log, ["started", "user speaks", "user stops", "abc"]);
    assert_eq!(room.judge.asked.load(Ordering::Relaxed), 1);
    room.quiet(4000);
    assert!(room.log().is_empty());
}

#[test]
fn unfinished_speech_waits_for_the_rest() {
    let mut room = Room::new();
    room.judge_says(Ok(0.1));
    room.say("abc", 200);
    room.quiet(1000);
    room.judge_says(Ok(0.9));
    room.say("def", 200);
    room.quiet(1000);
    assert_eq!(room.results(), ["started", "abcdef"]);
}

#[test]
fn a_turn_that_never_sounds_finished_ends_after_three_seconds() {
    for answer in [Ok(0.1), Err("no model".to_string())] {
        let mut room = Room::new();
        room.judge_says(answer);
        room.say("abc", 200);
        let ms = room.until(0.0, |r| r.engine.open.is_none());
        assert!((3000..3050).contains(&ms), "{ms} ms");
        assert_eq!(room.results(), ["started", "abc"]);
        assert_eq!(room.judge.asked.load(Ordering::Relaxed), 2);
    }
}

#[test]
fn the_second_look_can_end_it() {
    let mut room = Room::new();
    room.judge_says(Ok(0.1));
    room.say("abc", 200);
    room.quiet(400);
    room.judge_says(Ok(0.9));
    let ms = 400 + room.until(0.0, |r| r.engine.open.is_none());
    assert!((1200..1250).contains(&ms), "{ms} ms");
}

#[test]
fn the_second_look_does_not_end_a_sentence_that_is_written_with_dots() {
    for (ending, ends_after) in [("...", 3000), ("… ", 3000), (".", 1200)] {
        let mut room = Room::new();
        *room.model.ending.lock().unwrap() = ending;
        room.judge_says(Ok(0.1));
        room.say("abc", 200);
        room.quiet(400);
        room.judge_says(Ok(0.9));
        let ms = 400 + room.until(0.0, |r| r.engine.open.is_none());
        assert!((ends_after..ends_after + 50).contains(&ms), "{ms} ms");
    }
}

#[test]
fn a_second_of_quiet_in_a_sentence_does_not_end_it() {
    let mut room = Room::new();
    room.judge_says(Ok(0.1));
    room.say("abc", 200);
    // The detector takes any long quiet for the end.
    room.quiet(400);
    room.judge_says(Ok(0.9));
    room.quiet(700);
    room.say("def", 200);
    room.quiet(1000);
    assert_eq!(room.results(), ["started", "abcdef"]);
}

#[test]
fn going_on_while_it_is_checked_loses_nothing_and_sends_nothing_early() {
    let mut room = Room::new();
    *room.judge.closed.lock().unwrap() = true;
    room.model.open.send_replace(false);
    room.say("abc", 200);
    room.quiet(300);
    room.say("d", 100);
    // The answer to the first question comes only now.
    *room.judge.closed.lock().unwrap() = false;
    room.judge.opened.notify_all();
    room.model.open.send_replace(true);
    room.say("e", 200);
    assert_eq!(room.log(), ["started", "user speaks"]);
    room.quiet(300);
    assert_eq!(room.log(), ["user stops", "abcde"]);
}

#[test]
fn a_long_turn_comes_whole_and_in_order() {
    let mut room = Room::new();
    room.judge_says(Ok(0.1));
    let mut said = String::new();
    for i in 0..15 {
        let words = if i % 2 == 0 { "abcde" } else { "fghij" };
        said += words;
        room.say(words, 560);
        room.quiet(300);
    }
    room.quiet(3000);
    let results = room.results();
    let [_, heard] = &results[..] else {
        panic!("{results:?}");
    };
    assert_eq!(heard.replace(' ', ""), said);
    assert!(room.model.longest_ms.load(Ordering::Relaxed) < 30_000);
}

#[test]
fn a_minute_without_a_pause_is_one_utterance_of_short_pieces() {
    let mut room = Room::new();
    let words = "abcdefghij".repeat(6);
    room.say(&words, 1000);
    room.quiet(500);
    // A cut in the middle of a word leaves some of it on both sides.
    let results = room.results();
    let mut heard: Vec<char> = results[1].chars().filter(|c| *c != ' ').collect();
    heard.dedup();
    assert_eq!(heard, words.chars().collect::<Vec<_>>());
    assert_eq!(results.len(), 2);
    let longest = room.model.longest_ms.load(Ordering::Relaxed);
    assert!((26_000..30_000).contains(&longest), "{longest} ms");
}

#[test]
fn four_minutes_are_cut_after_three() {
    let mut room = Room::new();
    room.sound(179_000, word('a'));
    assert!(room.engine.open.is_some());
    room.sound(1100, word('a'));
    assert!(!room.last_utterance().1);
    room.sound(59_900, word('b'));
    room.quiet(500);
    let results = room.results();
    assert_eq!(results.len(), 3, "{results:?}");
    assert!(results[2].ends_with('b'));
    // More may have come before this one.
    room.say("c", 300);
    room.quiet(500);
    assert!(room.last_utterance().1);
}

#[test]
fn utterances_come_in_the_order_they_were_said() {
    let mut room = Room::new();
    room.model.open.send_replace(false);
    room.say("ab", 200);
    room.quiet(500);
    room.say("cd", 200);
    room.quiet(500);
    assert_eq!(room.results(), ["started"]);
    room.model.open.send_replace(true);
    room.quiet(10);
    assert_eq!(room.results(), ["ab", "cd"]);
}

#[test]
fn a_cough_is_no_speech_and_neither_are_no_words() {
    let mut room = Room::new();
    room.sound(120, 0.2);
    room.quiet(500);
    assert_eq!(room.results(), ["started", "no speech"]);
    // Long enough to be speech, but the model finds no words in it.
    room.sound(400, 0.011);
    room.quiet(500);
    assert_eq!(room.results(), ["no speech"]);
}

#[test]
fn what_cannot_be_written_down_is_said_so() {
    let mut room = Room::new();
    *room.model.fails.lock().unwrap() = true;
    room.say("abc", 200);
    room.quiet(500);
    let failed = ["error None: out of memory", "not written down"];
    assert_eq!(room.results()[1..], failed);
    *room.model.fails.lock().unwrap() = false;
    room.say("abc", 200);
    room.quiet(500);
    assert_eq!(room.results(), ["abc"]);
}

// Talking over speech.

#[test]
fn a_voice_pauses_speech_at_once_and_words_keep_it_paused() {
    let mut room = during_a_reply(3000);
    let ms = room.until(word('j'), Room::is_paused);
    assert!(ms <= 10 * FRAME_MS as usize, "{ms} ms");
    room.say("j", 700);
    room.quiet(5000);
    assert_eq!(room.results(), ["j (interrupts)"]);
    assert_eq!(room.calls(), ["pause"]);
    room.give(Input::Resume);
    assert_eq!(room.calls(), ["resume"]);
    room.quiet(1000);
    assert!(room.sounding());
}

#[test]
fn a_cough_lets_it_carry_on() {
    let mut room = during_a_reply(3000);
    room.sound(140, 0.2);
    let ms = 140 + room.until(0.0, |r| !r.is_paused());
    assert!(ms <= 400, "{ms} ms");
    assert_eq!(room.results(), ["no speech"]);
    assert_eq!(room.calls(), ["pause", "resume"]);
}

#[test]
fn hush_stops_what_is_being_made_and_nothing_of_it_plays_later() {
    let mut room = Room::new();
    room.speak(1, "500 ...");
    room.speak(2, "500");
    room.quiet(100);
    assert_eq!(room.voice.under_way.load(Ordering::Relaxed), 1);
    room.give(Input::Hush);
    assert_eq!(room.voice.under_way.load(Ordering::Relaxed), 0);
    // Samples that were already on their way.
    room.give(Input::Made(1, Made::Samples(vec![SPEECH; 4800])));
    room.give(Input::Made(1, Made::Done(Ok(()))));
    room.give(Input::Playing(1));
    room.give(Input::Played(1));
    assert!(!room.sounding());
    room.speak(3, "500");
    room.quiet(1000);
    let log = room.log();
    assert_eq!(
        log,
        ["started", "1 begins", "idle", "3 begins", "3 ends", "idle"]
    );
}

#[test]
fn after_a_hush_the_next_sentence_is_heard_though_it_was_paused() {
    let mut room = during_a_reply(3000);
    room.say("j", 700);
    room.quiet(500);
    assert!(room.is_paused());
    room.give(Input::Hush);
    room.speak(2, "500");
    room.quiet(1000);
    let results = room.results();
    let heard = ["j (interrupts)", "idle", "2 begins", "2 ends", "idle"];
    assert_eq!(results, heard);
    assert_eq!(room.calls(), ["pause", "clear", "resume"]);
}

#[test]
fn a_sentence_waits_until_the_user_has_spoken() {
    let mut room = Room::new();
    room.sound(80, 0.2);
    room.speak(1, "300");
    room.quiet(150);
    assert_eq!(room.results(), ["started"]);
    room.quiet(1000);
    assert_eq!(room.results(), ["no speech", "1 begins", "1 ends", "idle"]);

    room.say("a", 200);
    room.speak(2, "300");
    room.say("b", 200);
    room.quiet(1000);
    assert_eq!(room.results(), ["ab (interrupts)"]);
    room.give(Input::Resume);
    room.quiet(1000);
    assert_eq!(room.results(), ["2 begins", "2 ends", "idle"]);
}

#[test]
fn a_sentence_that_comes_while_words_are_written_down_was_interrupted() {
    let mut room = Room::new();
    room.model.open.send_replace(false);
    room.say("abc", 200);
    room.quiet(500);
    room.speak(1, "300");
    room.quiet(500);
    assert_eq!(room.results(), ["started"]);
    room.model.open.send_replace(true);
    room.quiet(500);
    assert_eq!(room.results(), ["abc (interrupts)"]);
    room.give(Input::Resume);
    room.quiet(500);
    assert_eq!(room.results(), ["1 begins", "1 ends", "idle"]);
}

#[test]
fn a_reply_to_ordinary_words_needs_no_answer_first() {
    let mut room = Room::new();
    room.say("abc", 200);
    room.quiet(500);
    room.speak(1, "300");
    room.quiet(500);
    let log = room.results();
    assert_eq!(log, ["started", "abc", "1 begins", "1 ends", "idle"]);
}

// What is spoken.

#[test]
fn sentences_follow_each_other_after_a_short_silence() {
    let mut room = Room::new();
    room.speak(1, "300 _600");
    room.speak(2, "_100 300 _400 300");
    let start = room.now;
    room.until(0.0, |r| r.speakers.lock().unwrap().sentences.len() == 1);
    // It ends with its last sound, not with the silence after it.
    assert!((290..=310).contains(&(room.now - start)));
    room.until(0.0, |r| !r.engine.speaker.busy());
    // 200 ms of the first one's silence is left.
    let whole = 300 + 200 + 100 + 300 + 400 + 300;
    assert!((whole - 10..=whole + 10).contains(&(room.now - start)));
    let log = ["1 begins", "1 ends", "2 begins", "2 ends", "idle"];
    assert_eq!(room.results()[1..], log);
}

#[test]
fn what_cannot_be_spoken_is_said_so_and_never_counts_as_spoken() {
    let mut room = Room::new();
    room.speak(1, "300 !");
    room.speak(2, "!");
    room.speak(3, "_300");
    room.speak(4, "300");
    room.quiet(2000);
    let log = [
        "error Some(1): the voice broke",
        "error Some(2): the voice broke",
        "error Some(3): The voice made no sound",
        "1 begins",
        "4 begins",
        "4 ends",
        "idle",
    ];
    assert_eq!(room.results()[1..], log);
}

#[test]
fn a_voice_that_hangs_does_not_leave_it_deaf() {
    let mut room = Room::with(EchoMode::Here, true);
    room.speak(1, "1000 ...");
    room.quiet(1500);
    room.say("a", 300);
    room.quiet(1500);
    assert_eq!(room.results(), ["started", "takes turns", "1 begins"]);
    room.say("b", 300);
    room.quiet(500);
    assert_eq!(room.results(), ["b (interrupts)"]);
}

// Its own voice.

#[test]
fn a_leak_is_dismissed_and_speech_carries_on() {
    let mut room = during_a_reply(3000);
    room.left = 0.4;
    room.until(0.0, Room::is_paused);
    let ms = room.until(0.0, |r| !r.is_paused());
    assert!(ms <= 600, "{ms} ms");
    assert_eq!(room.results(), ["own voice"]);
    // It never reached the speech model.
    assert_eq!(room.model.longest_ms.load(Ordering::Relaxed), 0);
}

#[test]
fn a_leak_that_the_strict_canceller_takes_out_pauses_nothing() {
    let mut room = Room::new();
    room.speak(1, "10000");
    room.quiet(3000);
    room.unsure.set(true);
    for _ in 0..3 {
        room.leak(400);
        room.quiet(1000);
    }
    // Nor does one that is still there when the speech ends.
    room.left = 0.4;
    room.until(0.0, |r| !r.engine.speaker.busy());
    room.left = 0.01;
    room.quiet(1000);
    assert!(!room.log().contains(&"user speaks".into()));
}

#[test]
fn a_voice_over_speech_that_is_sure_late_is_whole() {
    let mut room = during_a_reply(3000);
    room.unsure.set(true);
    room.say("ab", 200);
    assert!(!room.is_paused());
    room.unsure.set(false);
    room.say("c", 300);
    assert!(room.is_paused());
    room.quiet(500);
    assert_eq!(room.results(), ["abc (interrupts)"]);
}

#[test]
fn on_headphones_the_microphone_is_heard_as_it_is() {
    for (echo, words) in [(0.0, "a (interrupts)"), (0.3, "")] {
        let mut room = Room::new();
        room.echo = echo;
        room.speak(1, "300000");
        room.quiet(3000);
        // The canceller takes the person for an echo.
        room.kept = 0.0;
        room.say("a", 300);
        room.quiet(500);
        assert_eq!(room.results()[2..].concat(), words, "echo {echo}");
    }
}

#[test]
fn the_third_leak_within_a_minute_of_speech_is_the_last() {
    for (apart, turns) in [(29_000, true), (31_000, false)] {
        let mut room = during_a_reply(3000);
        for _ in 0..3 {
            room.leak(400);
            room.quiet(apart);
        }
        let mut expected = vec!["own voice"; 3];
        if turns {
            expected.push("takes turns");
        }
        assert_eq!(room.results(), expected, "{apart} ms apart");
    }
}

#[test]
fn words_over_speech_arrive_when_they_go_on_after_the_pause() {
    let mut room = during_a_reply(3000);
    // So quiet that the canceller takes 6 dB off the two together.
    room.say("a", 700);
    room.quiet(500);
    assert_eq!(room.results(), ["a (interrupts)"]);
}

#[test]
fn a_short_word_arrives_when_the_canceller_took_little_of_it() {
    let mut room = during_a_reply(3000);
    room.say("j", 220);
    room.quiet(500);
    assert_eq!(room.results(), ["j (interrupts)"]);
    room.give(Input::Resume);
    room.quiet(3000);
    room.say("a", 220);
    room.quiet(500);
    assert_eq!(room.results(), ["own voice"]);
}

#[test]
fn with_a_canceller_that_does_nothing_it_soon_takes_turns() {
    let mut room = Room::new();
    room.left = 1.0;
    room.speak(1, "20000");
    room.until(0.0, |r| r.engine.taking_turns);
    let log = ["1 begins", "own voice", "own voice", "own voice"];
    assert_eq!(room.results()[1..], [&log[..], &["takes turns"]].concat());
    room.calls();
    // From here on it hears neither itself nor the user while it speaks.
    room.quiet(5000);
    room.say("j", 500);
    room.until(0.0, |r| !r.engine.speaker.busy());
    room.quiet(500);
    assert_eq!(room.log(), ["1 ends", "idle"]);
    assert!(room.calls().is_empty());
    room.say("j", 300);
    room.quiet(500);
    assert_eq!(room.results(), ["j"]);
}

#[test]
fn on_headphones_it_trusts_itself_after_half_a_second() {
    let mut room = Room::new();
    room.headphones();
    room.speak(1, "20000");
    let ms = room.until(0.0, |r| r.engine.self_echo.proven());
    assert!((450..600).contains(&ms), "{ms} ms");
}

#[test]
fn an_echo_that_takes_400_ms_is_still_an_echo() {
    let mut room = Room::new();
    room.delay(400);
    room.speak(1, "3000");
    room.until(0.0, |r| r.engine.speaker.busy());
    room.until(0.0, |r| !r.engine.speaker.busy());
    room.quiet(100);
    room.leak(300);
    room.quiet(300);
    // The echo ended 300 ms ago, and the speech 700 ms ago.
    room.say("j", 300);
    room.quiet(500);
    let (quiet, ..) = room.last_utterance();
    let log = ["1 begins", "1 ends", "idle", "own voice", "j"];
    assert_eq!(room.results()[1..], log);
    assert!(quiet.abs_diff(300) <= FRAME_MS, "{quiet} ms");
}

#[test]
fn an_echo_that_leaks_after_a_break_in_the_sound_is_no_person() {
    let mut room = Room::new();
    room.delay(400);
    room.speak(1, "300000");
    room.quiet(5000);
    room.log();
    // The canceller finds a delay that is too short, and takes nothing out.
    room.give(Input::BrokeOff);
    room.found_delay.set(100);
    room.left = 1.0;
    room.until(0.0, Room::is_paused);
    room.until(0.0, |r| !r.is_paused() || r.engine.unanswered);
    room.delay(400);
    room.left = 0.01;
    room.quiet(2000);
    assert_eq!(room.results(), ["own voice"]);
}

#[test]
fn after_a_break_in_the_sound_the_user_is_still_heard() {
    let mut room = during_a_reply(3000);
    room.give(Input::BrokeOff);
    room.quiet(100);
    room.say("abcde", 200);
    room.quiet(500);
    assert_eq!(room.results(), ["abcde (interrupts)"]);
}

#[test]
fn leaks_on_what_were_headphones_are_soon_enough() {
    for delay_ms in [50, 100, 200, 300, 400] {
        let mut room = Room::new();
        room.headphones();
        room.speak(1, "300000");
        room.quiet(120_000);
        assert_eq!(room.results(), ["started", "1 begins"]);
        // They were unplugged. The canceller finds no delay and takes nothing
        // out.
        room.in_the_air.resize(delay_ms / STEP, 0.0);
        room.echo = 0.3;
        room.left = 1.0;
        let mut arrived = 0;
        while !room.engine.taking_turns {
            room.until(0.0, |r| r.engine.unanswered || r.engine.taking_turns);
            if room.engine.unanswered {
                arrived += 1;
                room.give(Input::Resume);
            }
        }
        assert!(arrived <= 2, "{arrived} arrived with {delay_ms} ms");
        room.results();
        room.quiet(10_000);
        assert!(room.log().is_empty());
        // Nor does the last of it, which is still in the air.
        room.give(Input::Hush);
        room.quiet(1000);
        assert_eq!(room.log(), ["idle"], "with {delay_ms} ms");
    }
}

#[test]
fn a_leak_that_a_hold_cuts_short_is_dismissed() {
    let mut room = during_a_reply(3000);
    room.leak(200);
    room.give(Input::Hold(HoldSource::Page, true));
    assert_eq!(room.results(), ["own voice", "held"]);
}

#[test]
fn a_few_short_words_over_a_long_reply_are_no_echo() {
    let mut room = during_a_reply(3000);
    for _ in 0..5 {
        room.say("j", 220);
        room.quiet(500);
        room.give(Input::Resume);
        room.quiet(6000);
    }
    assert_eq!(room.results(), ["j (interrupts)"; 5]);
}

#[test]
fn too_many_crumbs_after_the_last_word_are_enough_too() {
    let mut expected = vec!["no speech"; 5];
    expected.push("takes turns");
    let mut room = Room::new();
    let mut got = vec![];
    for id in 1..=5 {
        room.speak(id, "1000");
        room.until(0.0, |r| !r.engine.speaker.busy());
        room.quiet(150);
        room.sound(130, 0.05);
        room.quiet(600);
        got.extend(room.results());
    }
    got.retain(|e| e == "no speech" || e == "own voice" || e == "takes turns");
    assert_eq!(got, expected);
}

#[test]
fn noise_that_outlasts_the_speech_is_no_echo() {
    let mut room = during_a_reply(3000);
    for _ in 0..5 {
        room.sound(600, 0.2);
        room.quiet(500);
        room.give(Input::Resume);
        room.quiet(500);
    }
    assert_eq!(room.results(), ["Okay. (interrupts)"; 5]);
}

// In a browser, which takes the echo out itself.

/// A page where the user has spoken once and a long reply is playing.
fn upstream_reply() -> Room {
    let mut room = Room::with(EchoMode::Upstream, false);
    room.say("j", 400);
    room.quiet(500);
    room.speak(1, "300000");
    room.quiet(2000);
    assert_eq!(room.results(), ["started", "j", "1 begins"]);
    room
}

#[test]
fn upstream_a_quiet_leak_is_dismissed_each_time() {
    for late in [0, 300] {
        let mut room = upstream_reply();
        room.says_stopped_after = late;
        for _ in 0..2 {
            // 20 dB under the user's voice.
            let left = std::mem::replace(&mut room.left, word('j') / 0.09 / 10.0);
            room.until(0.0, Room::is_paused);
            room.until(0.0, |r| !r.is_paused());
            room.left = left;
            room.quiet(4000);
        }
        assert_eq!(room.results(), ["own voice"; 2], "{late} ms late");
    }
}

#[test]
fn upstream_a_loud_leak_arrives_until_there_were_three() {
    let mut room = upstream_reply();
    room.left = word('j') / 0.09;
    let mut arrived = 0;
    while !room.engine.taking_turns {
        room.until(0.0, |r| r.engine.unanswered || r.engine.taking_turns);
        if room.engine.unanswered {
            arrived += 1;
            room.give(Input::Resume);
        }
    }
    assert_eq!(arrived, 2);
    // The third is not answered any more.
    assert_eq!(room.results()[2..], ["own voice", "takes turns"]);
    room.quiet(5000);
    assert!(room.log().is_empty());
}

#[test]
fn upstream_a_stranger_has_to_outlast_the_speech() {
    let mut room = Room::with(EchoMode::Upstream, false);
    room.speak(1, "300000");
    room.quiet(2000);
    room.say("j", 220);
    room.quiet(1000);
    room.say("j", 700);
    room.quiet(500);
    let log = ["started", "1 begins", "own voice", "j (interrupts)"];
    assert_eq!(room.results(), log);
}

#[test]
fn upstream_taking_turns_waits_until_the_page_has_gone_quiet() {
    let mut room = Room::with(EchoMode::Upstream, true);
    room.says_stopped_after = 1000;
    room.left = 1.0;
    room.speak(1, "1000");
    room.until(0.0, |r| !r.engine.speaker.busy());
    room.say("a", 500);
    room.quiet(700);
    room.say("b", 300);
    room.quiet(500);
    let log = ["started", "takes turns", "1 begins", "1 ends", "idle", "b"];
    assert_eq!(room.results(), log);
}

// A muted microphone.

/// Mutes the microphone, or gives it back its sound.
fn mutes(room: &mut Room, muted: bool, ms: usize) -> Vec<String> {
    room.muted = muted;
    room.quiet(ms);
    room.results()
}

#[test]
fn a_microphone_that_is_muted_is_told_of_once_each_time() {
    for echo in [EchoMode::Here, EchoMode::Upstream] {
        let mut room = Room::with(echo, false);
        assert_eq!(room.results(), ["started"]);
        assert!(mutes(&mut room, true, 3900).is_empty(), "{echo:?}");
        assert_eq!(mutes(&mut room, true, 200), ["no sound"], "{echo:?}");
        assert!(mutes(&mut room, true, 10_000).is_empty(), "{echo:?}");
        // A room where nobody speaks is enough.
        assert!(mutes(&mut room, false, 10_000).is_empty(), "{echo:?}");
        assert_eq!(mutes(&mut room, true, 10_000), ["no sound"], "{echo:?}");
        room.muted = false;
        room.say("abc", 200);
        room.quiet(1000);
        assert_eq!(room.results(), ["abc"], "{echo:?}");
    }
}

#[test]
fn a_microphone_that_is_muted_from_the_start_is_told_of() {
    let ears = Ears::new(
        48_000,
        SPEECH_RATE,
        None,
        std::array::from_fn(|_| Box::new(Loud) as _),
    );
    let options = ConversationOptions {
        echo: EchoMode::Upstream,
        take_turns: false,
    };
    let mut room = Room::build(options, ears, read_words);
    let seconds = |n: usize, room: &mut Room| {
        for _ in 0..n * 100 {
            let samples = vec![0.0; 480];
            room.give(Input::Mic(Block { samples, lost: 0 }));
        }
    };
    // As long as a slow device may take to begin.
    seconds(3, &mut room);
    assert_eq!(room.log(), ["started"]);
    seconds(2, &mut room);
    assert_eq!(room.log(), ["no sound"]);
}

#[test]
fn a_hold_is_no_muted_microphone() {
    for source in [HoldSource::Page, HoldSource::ReadAloud] {
        let mut room = Room::new();
        room.muted = true;
        room.quiet(3000);
        room.give(Input::Hold(source, true));
        room.quiet(6000);
        room.give(Input::Hold(source, false));
        room.quiet(3500);
        assert_eq!(room.results(), ["started", "held", "released"]);
        room.quiet(1000);
        assert_eq!(room.results(), ["no sound"]);
        // It was told, and no sound has come since.
        room.give(Input::Hold(source, true));
        room.quiet(1000);
        room.give(Input::Hold(source, false));
        room.quiet(6000);
        assert_eq!(room.results(), ["held", "released"]);
    }
}

#[test]
fn a_muted_microphone_is_told_of_during_a_reply() {
    let mut room = during_a_reply(2000);
    assert_eq!(mutes(&mut room, true, 5000), ["no sound"]);
}

#[test]
fn upstream_the_noise_that_a_browser_adds_is_no_sound_of_the_microphone() {
    let mut room = Room::with(EchoMode::Upstream, false);
    room.says_stopped_after = 200;
    assert_eq!(mutes(&mut room, true, 5000), ["started", "no sound"]);
    for id in 1..4 {
        room.speak(id, "3000");
        room.quiet(10_000);
        let log = [format!("{id} begins"), format!("{id} ends"), "idle".into()];
        assert_eq!(room.results(), log);
    }
    assert!(mutes(&mut room, false, 1000).is_empty());
    // Muted again while it speaks: that shows only after the speech.
    room.speak(4, "8000");
    room.quiet(1000);
    assert_eq!(mutes(&mut room, true, 6500), ["4 begins"]);
    assert_eq!(mutes(&mut room, true, 6000), ["4 ends", "idle", "no sound"]);
}

#[test]
fn audio_that_was_lost_is_no_muted_microphone() {
    let mut room = Room::new();
    room.muted = true;
    room.quiet(3000);
    let samples = vec![0.0; 160];
    room.clean.borrow_mut().extend([0.0; 1760]);
    room.give(Input::Mic(Block {
        samples,
        lost: 1600,
    }));
    room.quiet(3500);
    assert_eq!(room.results(), ["started"]);
}

// What an utterance says about itself.

#[test]
fn quiet_ms_counts_from_when_the_echo_had_gone() {
    for (delay, taking_turns) in [(100, false), (400, false), (400, true)] {
        let mut room = Room::with(EchoMode::Here, taking_turns);
        room.delay(delay);
        room.speak(1, "2000");
        room.until(0.0, |r| r.engine.speaker.in_sentence());
        room.until(0.0, |r| !r.engine.speaker.busy());
        room.quiet(delay + 500);
        room.say("j", 300);
        room.quiet(500);
        let (quiet, clean, interrupted) = room.last_utterance();
        assert!(quiet.abs_diff(500) <= FRAME_MS, "{quiet} ms after {delay}");
        assert!(clean && !interrupted);
    }
}

#[test]
fn on_headphones_an_answer_just_after_the_question_counts() {
    let mut room = Room::new();
    room.headphones();
    room.speak(1, "3000");
    room.until(0.0, |r| r.engine.speaker.in_sentence());
    room.until(0.0, |r| !r.engine.speaker.busy());
    room.quiet(400);
    room.say("a", 300);
    room.quiet(500);
    let (quiet, clean, interrupted) = room.last_utterance();
    assert!((250..=400).contains(&quiet), "{quiet} ms");
    assert!(clean && !interrupted);
}

#[test]
fn over_speech_there_was_no_quiet() {
    let mut room = during_a_reply(3000);
    room.say("j", 700);
    room.quiet(500);
    assert_eq!(room.last_utterance(), (0, true, true));
}

#[test]
fn a_word_right_after_dropped_audio_may_miss_its_start() {
    for (quiet, clean) in [(150, false), (250, true)] {
        let mut room = Room::new();
        room.clean.borrow_mut().extend([0.0; 800 + 160]);
        room.give(Input::Mic(Block {
            samples: vec![0.0; 160],
            lost: 800,
        }));
        room.quiet(quiet);
        room.say("a", 300);
        room.quiet(500);
        assert_eq!(room.last_utterance().1, clean, "after {quiet} ms");
    }
}

// Holding it.

#[test]
fn it_goes_on_when_the_last_hold_has_ended() {
    let mut room = during_a_reply(3000);
    room.give(Input::Hold(HoldSource::Page, true));
    assert!(room.is_paused());
    room.give(Input::Hold(HoldSource::ReadAloud, true));
    room.quiet(500);
    room.give(Input::Hold(HoldSource::Page, false));
    room.give(Input::Resume);
    room.say("a", 500);
    room.quiet(500);
    assert!(room.is_paused());
    assert_eq!(room.log(), ["held"]);
    room.give(Input::Hold(HoldSource::ReadAloud, false));
    assert!(!room.is_paused());
    assert_eq!(room.log(), ["released"]);
    assert_eq!(room.calls(), ["pause", "resume"]);
}

#[test]
fn what_a_hold_cuts_off_is_sent_but_is_not_clean() {
    let mut room = Room::new();
    room.say("a", 300);
    room.give(Input::Hold(HoldSource::ReadAloud, true));
    room.speak(1, "300");
    room.quiet(1000);
    assert_eq!(room.results(), ["started", "held", "a"]);
    assert!(room.events.lock().unwrap().is_empty());
    // What was being played may still sound for a moment.
    room.give(Input::Hold(HoldSource::ReadAloud, false));
    room.sound(300, 0.1);
    room.quiet(1000);
    assert_eq!(room.results(), ["released", "1 begins", "1 ends", "idle"]);
}

#[test]
fn taking_turns_from_the_start() {
    let mut room = Room::with(EchoMode::Here, true);
    assert_eq!(room.log(), ["started", "takes turns"]);
    room.speak(1, "2000");
    room.quiet(500);
    room.say("a", 500);
    room.quiet(1500);
    assert_eq!(room.log(), ["1 begins", "1 ends", "idle"]);
    room.say("b", 300);
    room.quiet(500);
    assert_eq!(room.results(), ["b"]);
}

#[test]
fn stopping_drops_everything() {
    let mut room = during_a_reply(3000);
    let stopped = room.engine.take(Input::Stop(ConversationStop::Device));
    assert!(stopped.is_break());
    assert_eq!(room.log(), ["idle", "stopped: Device"]);
    assert_eq!(room.calls(), ["clear"]);
}

// With the real canceller and voice detector.

/// Runs the engine on real sound. One endless reply is playing, and pauses
/// when it is told to.
struct RealRoom {
    room: Room,
    /// What the speakers were given.
    played: Vec<f32>,
    heard: usize,
}

impl RealRoom {
    fn new(canceller: Box<dyn Cancel>, read: fn(&[u8]) -> String) -> Self {
        let detector = || Box::new(Detector::default_boxed());
        let ears = Ears::new(
            RATE,
            RATE,
            Some(canceller),
            [detector(), detector(), detector()],
        );
        let options = ConversationOptions {
            echo: EchoMode::Here,
            take_turns: false,
        };
        Self {
            room: Room::build(options, ears, read),
            played: vec![],
            heard: 0,
        }
    }

    fn start_reply(&mut self) {
        self.room.speak(1, "10 ...");
        self.room.give(Input::Playing(1));
    }

    /// The speakers take the reply's next samples, or silence when paused.
    fn play(&mut self, reply: &[f32]) {
        let mut samples = reply.to_vec();
        if self.room.is_paused() {
            samples.fill(0.0);
        }
        self.played.extend(&samples);
        self.room.give(Input::Speakers(Block { samples, lost: 0 }));
    }

    fn hear(&mut self, samples: Vec<f32>) {
        self.heard += samples.len();
        self.room.give(Input::Mic(Block { samples, lost: 0 }));
    }
}

#[test]
fn words_said_over_a_reply_in_a_real_room_arrive() {
    let mut real = RealRoom::new(Box::new(EchoCanceller::new()), recognise);
    real.room.judge_says(Ok(0.1));
    let mut air = test_room::Room::new(100);
    let reply = test_room::speech(20, 110.0, 1);
    let echo = power(&test_room::through_room(&reply, 100));
    let mut next = reply.as_chunks::<160>().0.iter().cycle();
    let mut clips = test_room::CLIPS.iter();
    let mut clip = vec![0.0; SECOND];
    let mut results = vec![];
    while results.len() < 4 {
        // A second of quiet, then the reply, and each clip 5 s after it began
        // or went on.
        if real.heard == SECOND {
            real.start_reply();
        }
        let block = next.next().unwrap();
        real.play(if real.heard < SECOND {
            &[0.0; 160]
        } else {
            block
        });
        let from = real.heard;
        let mut mic = air.hear(&real.played, from..from + 160);
        for (m, c) in mic.iter_mut().zip(clip.drain(..160.min(clip.len()))) {
            *m += c;
        }
        real.hear(mic);
        assert!(real.heard < 60 * SECOND, "{:?}", real.room.log());
        if real.room.engine.unanswered || real.heard == SECOND {
            real.room.give(Input::Resume);
            results.extend(real.room.results());
            results.retain(|r| r.ends_with("(interrupts)"));
            if let Some((_, wav, _)) = clips.next() {
                // 6 dB louder than the echo, as at a desk.
                let said = test_room::samples(wav);
                let gain = (4.0 * echo / power(&said)).sqrt();
                clip = vec![0.0; 5 * SECOND];
                clip.extend(said.iter().map(|s| s * gain));
            }
        }
    }
    let said = test_room::CLIPS.map(|(words, ..)| format!("{words} (interrupts)"));
    assert_eq!(results, said);
    assert!(!real.room.engine.taking_turns);
}

/// Plays a reply after a second of quiet, with the real canceller, to a person
/// whose usual voice is at -20 dB. The microphone hears what `air` makes of what
/// was played, and `clip` from `clip_at` on. Gives what came of it in `seconds`.
fn reply_heard_through(
    mut air: impl FnMut(&[f32], std::ops::Range<usize>) -> Vec<f32>,
    (clip, clip_at): (&[f32], usize),
    read: fn(&[u8]) -> String,
    seconds: usize,
) -> Vec<String> {
    let mut real = RealRoom::new(Box::new(EchoCanceller::new()), read);
    real.room.judge_says(Ok(0.1));
    let usual = Voiced {
        at: 0,
        mic: 0.01,
        clean: 0.01,
        sure: true,
    };
    real.room.engine.self_echo.learn_voice(&[usual]);
    let reply = [vec![0.0; SECOND], test_room::speech(20, 110.0, 1)].concat();
    let mut results = vec![];
    for block in reply[..seconds * SECOND].as_chunks::<160>().0 {
        let from = real.heard;
        if from == SECOND {
            real.start_reply();
        }
        real.play(block);
        let mut mic = air(&real.played, from..from + 160);
        if from >= clip_at {
            let person = clip.iter().skip(from - clip_at);
            mic.iter_mut().zip(person).for_each(|(m, c)| *m += c);
        }
        real.hear(mic);
        if real.room.engine.unanswered {
            real.room.give(Input::Resume);
        }
        results.extend(real.room.results());
    }
    results.retain(|r| r != "started" && r != "1 begins");
    results
}

#[test]
fn an_echo_that_begins_during_a_reply_is_its_own() {
    // As when headphones come off, and the sound stays on the same output.
    let results = |begins: f32, ring_ms| {
        let from = (begins * SECOND as f32) as usize / 160 * 160;
        let mut room = test_room::Room::ringing(100, ring_ms);
        let air = |played: &[f32], at: std::ops::Range<usize>| {
            room.hear(if at.start < from { &[] } else { played }, at)
        };
        reply_heard_through(air, (&[], 0), |_| "words".into(), begins as usize + 6)
    };
    for begins in [4.0, 6.1, 9.3, 12.5] {
        let results = results(begins, 150);
        assert!(!results.is_empty(), "from {begins} s");
        assert!(
            results.iter().all(|r| r == "own voice"),
            "from {begins} s: {results:?}"
        );
    }
    // Where sound rings on, its end alone is as long as a word.
    for begins in [4.0, 9.3] {
        let results = results(begins, 600);
        assert_eq!(results[0], "own voice", "from {begins} s: {results:?}");
    }
}

#[test]
fn a_short_word_is_heard_right_after_an_echo_began() {
    // As when a microphone comes off hold during a reply, to say "stop". The
    // canceller hasn't shown yet that it works.
    let from = 8 * SECOND;
    let words = [(400, 1000), (300, 1000), (400, 1200), (400, 1000)];
    for ((name, wav, _), (ms, after)) in test_room::CLIPS.into_iter().zip(words) {
        let clip = test_room::samples(wav);
        let first = loudness(&clip).iter().position(|l| *l > 0.01).unwrap() * FRAME;
        let word = &clip[first..first + ms * 16];
        let gain = 0.1 / power(word).sqrt();
        let word: Vec<f32> = word.iter().map(|s| s * gain).collect();
        let mut room = test_room::Room::ringing(100, 150);
        let air = |played: &[f32], at: std::ops::Range<usize>| {
            let echo = room.hear(if at.start < from { &[] } else { played }, at);
            echo.iter().map(|s| s * 0.2).collect()
        };
        let said = (&word[..], from + after * 16);
        let results = reply_heard_through(air, said, |_| "words".into(), 13);
        let heard = results.iter().any(|r| r == "words (interrupts)");
        assert!(heard, "{name}: {results:?}");
    }
}

#[test]
fn an_echo_that_begins_again_and_again_is_no_reason_to_take_turns() {
    // As when a microphone goes on and off hold.
    let mut room = test_room::Room::ringing(100, 150);
    let air = |played: &[f32], at: std::ops::Range<usize>| {
        let on_hold = at.start / SECOND % 6 < 5;
        room.hear(if on_hold { &[] } else { played }, at)
    };
    let results = reply_heard_through(air, (&[], 0), |_| "words".into(), 20);
    assert!(results.len() >= 3, "{results:?}");
    assert!(results.iter().all(|r| r == "own voice"), "{results:?}");
}

#[test]
fn an_echo_that_takes_another_way_is_its_own() {
    // As when somebody moves, and the canceller has to learn the room again.
    for (delay, moves) in [(20, 4.0f32), (20, 11.1), (30, 9.3), (40, 9.3), (60, 9.3)] {
        let from = (moves * SECOND as f32) as usize / 160 * 160;
        let mut rooms = [100, delay].map(|delay| test_room::Room::ringing(delay, 150));
        let air = |played: &[f32], at: std::ops::Range<usize>| {
            rooms[usize::from(at.start >= from)].hear(played, at)
        };
        let seconds = moves as usize + 6;
        let results = reply_heard_through(air, (&[], 0), |_| "words".into(), seconds);
        let own = results.iter().any(|r| r == "own voice");
        let words = results.iter().any(|r| r.starts_with("words"));
        assert!(own && !words, "{delay} ms from {moves} s: {results:?}");
    }
}

#[test]
fn on_headphones_a_person_is_no_echo() {
    for (words, wav, _) in test_room::CLIPS {
        let clip = test_room::samples(wav);
        for at in [4, 8] {
            let said = (&clip[..], at * SECOND);
            let mut room = test_room::Room::ringing(100, 150);
            let results = reply_heard_through(|_, at| room.hear(&[], at), said, recognise, at + 8);
            assert_eq!(results, [format!("{words} (interrupts)")]);
        }
    }
}

/// A recording that the `echo_check` example left.
#[derive(Clone)]
struct Recording {
    mic: Vec<f32>,
    played: Vec<f32>,
    /// For each 10 ms of `mic`, how much of `played` came before it.
    order: Vec<usize>,
    /// The 10 ms in which the speakers broke off.
    broke_off: Option<usize>,
    /// What a person says over it.
    person: Vec<f32>,
}

impl Recording {
    fn load(dir: &std::path::Path) -> Self {
        let floats = |name| {
            let wav = std::fs::read(dir.join(name)).unwrap();
            let data = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
            let samples = wav[data..].as_chunks::<4>().0;
            samples.iter().map(|b| f32::from_le_bytes(*b)).collect()
        };
        let order = std::fs::read_to_string(dir.join("order.txt")).unwrap();
        Self {
            mic: floats("mic.wav"),
            played: floats("played.wav"),
            order: order.lines().map(|l| l.trim().parse().unwrap()).collect(),
            broke_off: None,
            person: vec![],
        }
    }

    /// The same, but the speakers broke off for `ms` after `seconds`.
    fn with_break(&self, seconds: usize, ms: usize) -> Self {
        let (at, blocks) = (seconds * 100, ms / 10);
        let (mic, later) = self.mic.split_at(at * 160);
        let room = self.quiet_room().iter().cycle().take(blocks * 160);
        let (order, order_later) = self.order.split_at(at);
        let stuck = vec![order[at - 1]; blocks];
        Self {
            mic: mic.iter().chain(room).chain(later).copied().collect(),
            played: self.played.clone(),
            order: [order, &stuck, order_later].concat(),
            broke_off: Some(at),
            person: vec![],
        }
    }

    /// The same with `pause` seconds after `seconds` in which nothing was
    /// played, as between two replies.
    fn with_pause(&self, seconds: usize, pause: usize, delay_ms: i64) -> Self {
        let (at, blocks) = (seconds * 100, pause * 100);
        // What was playing then is still on its way to the microphone.
        let (mic, later) = self.mic.split_at(at * 160 + (delay_ms * MS) as usize);
        let room = self.quiet_room().iter().cycle().take(blocks * 160);
        let (order, order_later) = self.order.split_at(at);
        let from = order_later[0];
        let (played, played_later) = self.played.split_at(from);
        let silent = (0..blocks).map(|i| from + i * 160);
        let after = order_later.iter().map(|o| o + blocks * 160);
        Self {
            mic: mic.iter().chain(room).chain(later).copied().collect(),
            played: [played, &vec![0.0; blocks * 160], played_later].concat(),
            order: order.iter().copied().chain(silent).chain(after).collect(),
            ..self.clone()
        }
    }

    /// The same, but a person says the clips over it, as loud as the person in
    /// the recording: one every 5 s, from `seconds` on.
    fn with_person(&self, seconds: usize, loud_db: f32) -> Self {
        let mut person = vec![0.0; self.mic.len()];
        for (i, (_, wav, _)) in test_room::CLIPS.iter().enumerate() {
            let clip = test_room::samples(wav);
            let voice = clip.as_chunks::<FRAME>().0.iter();
            let voice: Vec<f32> = voice
                .filter(|f| power(*f) > 1e-4)
                .flatten()
                .copied()
                .collect();
            let gain = (10f32.powf(loud_db / 10.0) / power(&voice)).sqrt();
            let from = (seconds + 5 * i) * SECOND;
            for (p, c) in person[from..].iter_mut().zip(clip) {
                *p = c * gain;
            }
        }
        Self {
            person,
            ..self.clone()
        }
    }

    /// Its quietest 200 ms, to put in place of an echo that wouldn't be there.
    fn quiet_room(&self) -> &[f32] {
        let (stretches, _) = self.mic.as_chunks::<3200>();
        let heard = stretches.iter().filter(|s| s.iter().any(|x| *x != 0.0));
        heard
            .min_by(|a, b| power(*a).total_cmp(&power(*b)))
            .unwrap()
    }

    /// The same after `quiet` blocks of 10 ms in which nothing was played and
    /// the room was as quiet as it gets. The speakers run ahead of the
    /// microphone, or behind it, as far as they do in the rest of it.
    fn after_quiet(&self, quiet: usize) -> Self {
        /// Blocks in which the devices were still starting.
        const STARTING: usize = 30;
        if quiet == 0 {
            return self.clone();
        }
        let silence = quiet * 160;
        let room = self.quiet_room().iter().cycle().take(silence);
        let ahead = |i: usize| self.order[i] as i64 - (i * 160) as i64;
        let started = silence + self.order[STARTING];
        let mut before = 0;
        let order = (0..quiet + self.order.len()).map(|i| {
            let now = if i < quiet + STARTING {
                let usual = (i * 160) as i64 + ahead(STARTING + i % 100);
                usual.clamp(0, started as i64) as usize
            } else {
                silence + self.order[i - quiet]
            };
            before = now.max(before);
            before
        });
        Self {
            order: order.collect(),
            mic: room.chain(&self.mic).copied().collect(),
            played: [&vec![0.0; silence][..], &self.played].concat(),
            broke_off: self.broke_off.map(|at| at + quiet),
            person: [&vec![0.0; silence], &self.person[..]].concat(),
        }
    }

    /// Plays the half in which nobody spoke, after `quiet` seconds, with the
    /// pauses that weren't in the recording: `delay_ms` after one began, the
    /// echo fades out over 100 ms. Returns what happened, and when.
    fn replay(&self, canceller: Box<dyn Cancel>, delay_ms: i64, quiet: usize) -> Replayed {
        const QUIET_HALF: usize = 26;
        let Self {
            mic,
            played,
            order,
            broke_off,
            person,
        } = self.after_quiet(quiet * 100);
        let delay = (delay_ms * MS) as usize;
        let mut real = RealRoom::new(canceller, |_| "words".into());
        let room = self.quiet_room();
        let mut given = 0;
        let mut paused_at = None;
        let mut back_at = 0;
        let mut happened = vec![];
        for (i, before) in order.iter().enumerate().take((quiet + QUIET_HALF) * 100) {
            if broke_off == Some(i) {
                real.room.give(Input::BrokeOff);
            }
            let before = (*before).min(played.len());
            if given <= quiet * SECOND && before > quiet * SECOND {
                real.start_reply();
            }
            real.play(&played[given..before]);
            given = before;
            let at = i * 160;
            let heard = (at..at + 160).map(|t| {
                let echo = match paused_at {
                    Some(paused) if t > paused + delay => {
                        let faded = (t - paused - delay) as f32 / 1600.0;
                        10f32.powf(-3.0 * faded)
                    }
                    None if t < back_at => 0.0,
                    _ => 1.0,
                };
                let person = person.get(t).copied().unwrap_or_default();
                mic[t] * echo + room[t % room.len()] * (1.0 - echo) + person
            });
            real.hear(heard.collect());
            if real.room.engine.unanswered {
                real.room.give(Input::Resume);
            }
            match (real.room.is_paused(), paused_at) {
                (true, None) => paused_at = Some(at + 160),
                (false, Some(_)) => {
                    paused_at = None;
                    back_at = at + 160 + delay;
                }
                _ => {}
            }
            let seconds = at as f32 / RATE as f32 - quiet as f32;
            happened.extend(real.room.results().into_iter().map(|e| (seconds, e)));
        }
        happened.retain(|(_, e)| e != "started" && e != "1 begins");
        let engine = &real.room.engine;
        Replayed {
            delay_ms: engine.ears.delay_ms(),
            proven: engine.self_echo.proven(),
            happened,
        }
    }
}

struct Replayed {
    delay_ms: i64,
    proven: bool,
    happened: Vec<(f32, String)>,
}

impl Replayed {
    /// How many utterances it made of its own voice.
    fn words(&self) -> usize {
        let words = self.happened.iter().filter(|(_, e)| e.starts_with("words"));
        words.count()
    }
}

impl std::fmt::Display for Replayed {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let proven = if self.proven { "proven" } else { "not proven" };
        write!(f, "{} ms, {proven}:", self.delay_ms)?;
        if self.happened.is_empty() {
            write!(f, " nothing")?;
        }
        for (at, what) in &self.happened {
            write!(f, " {at:.1} s {what};")?;
        }
        Ok(())
    }
}

/// Phase 01's recordings, and how long the echo takes in each, in ms: from when
/// the canceller was given a sound until its strongest path came back.
const ROOM_CHECKS: [(&str, i64); 5] = [
    ("desk", 224),
    ("mac-jlab", 81),
    ("windows-jlab", 85),
    ("mac", 78),
    ("windows-webcam", 110),
];
/// The microphones that passed phase 01's check, and how loud the person's
/// voice was in them, in dB.
const PASSED: [(&str, f32); 3] = [
    ("desk", -25.0),
    ("mac-jlab", -16.3),
    ("windows-jlab", -19.1),
];

fn room_check(name: &str) -> Recording {
    let rooms = std::env::var_os("HARUSPEX_ROOM_CHECKS").expect("HARUSPEX_ROOM_CHECKS is set");
    Recording::load(&std::path::Path::new(&rooms).join(name))
}

/// A canceller that takes nothing out, but may know the delay.
struct Broken(i64);

impl Cancel for Broken {
    fn render(&mut self, _samples: &[f32]) {}
    fn capture(&mut self, frame: &[f32; echo::FRAME]) -> Cleaned {
        Cleaned::same(*frame)
    }
    fn delay_ms(&self) -> i64 {
        self.0
    }
}

/// Needs the recordings of phase 01's room checks, which hold a real person's
/// voice and stay out of the repository. From `src-tauri/`:
/// `HARUSPEX_ROOM_CHECKS=<folder> cargo test -p haruspex-services --lib \
/// -- --ignored --nocapture nothing_it_says_in_a_real_room`
#[test]
#[ignore]
fn nothing_it_says_in_a_real_room_comes_back_as_words() {
    let replay = |(name, delay_ms): (&'static str, i64)| {
        let recording = room_check(name);
        // The overview allows one stray phrase with a mic that lets echo
        // through. With a canceller that does nothing, the third takes turns.
        let stray = usize::from(name == "windows-webcam");
        let mut told = format!("{name}\n");
        let mut right = true;
        for quiet in [0, 1, 3] {
            for (which, canceller, most) in [
                (
                    "works",
                    Box::new(EchoCanceller::new()) as Box<dyn Cancel>,
                    stray,
                ),
                ("does nothing", Box::new(Broken(delay_ms)), 2),
                ("finds nothing", Box::new(Broken(0)), 2),
            ] {
                let replayed = recording.replay(canceller, delay_ms, quiet);
                right &= replayed.words() <= most;
                told += &format!("  {quiet} s of quiet, canceller {which}: {replayed}\n");
            }
        }
        (told, right)
    };
    let results = std::thread::scope(|threads| {
        let running = ROOM_CHECKS.map(|r| threads.spawn(move || replay(r)));
        running.map(|thread| thread.join().unwrap())
    });
    let told: String = results.iter().map(|(told, _)| told.as_str()).collect();
    println!("{told}");
    assert!(results.iter().all(|(_, right)| *right), "too many words");
}

/// Also needs the recordings.
#[test]
#[ignore]
fn in_a_real_room_it_hears_a_person_and_not_itself_after_a_pause() {
    // How far into the speech the pause comes, and how long it is, in seconds.
    const PAUSES: [(usize, usize); 6] = [(5, 1), (5, 3), (9, 2), (13, 1), (13, 4), (17, 2)];
    let replay = |(name, loud_db): (&'static str, f32)| {
        let delay_ms = ROOM_CHECKS.iter().find(|(n, _)| *n == name).unwrap().1;
        let recording = room_check(name);
        let replays = PAUSES.map(|(seconds, pause)| {
            let paused = recording.with_pause(seconds, pause, delay_ms);
            let hear = |r: &Recording| r.replay(Box::new(EchoCanceller::new()), delay_ms, 0);
            let (alone, person) = (hear(&paused), hear(&paused.with_person(3, loud_db)));
            println!("{name}, {pause} s after {seconds} s: {alone} With a person: {person}");
            (alone.words(), person.words())
        });
        let alone: usize = replays.iter().map(|(alone, _)| alone).sum();
        let person: usize = replays.iter().map(|(_, person)| person).sum();
        (name, alone, person)
    };
    let results = std::thread::scope(|threads| {
        let running = PASSED.map(|r| threads.spawn(move || replay(r)));
        running.map(|thread| thread.join().unwrap())
    });
    println!("{results:?}");
    for (name, alone, person) in results {
        assert_eq!(alone, 0, "{name}");
        // Four phrases each time, some in two pieces. One may be missed.
        assert!(person >= 23, "{name}: {person}");
    }
}

/// Also needs the recordings.
#[test]
#[ignore]
fn nothing_it_says_in_a_real_room_comes_back_after_a_break_in_the_sound() {
    const BREAKS: [usize; 5] = [20, 60, 100, 200, 400];
    let words = |(name, delay_ms): (&'static str, i64), ms: usize| {
        let recording = room_check(name);
        let replay = |seconds| {
            let broken = recording.with_break(seconds, ms);
            let replayed = broken.replay(Box::new(EchoCanceller::new()), delay_ms, 0);
            println!("{name}, {ms} ms after {seconds} s: {replayed}");
            replayed.words()
        };
        (7..22).step_by(2).map(replay).sum::<usize>()
    };
    let results = std::thread::scope(|threads| {
        let running =
            ROOM_CHECKS.map(|room| BREAKS.map(|ms| threads.spawn(move || words(room, ms))));
        running.map(|room| room.map(|thread| thread.join().unwrap()))
    });
    for ((name, _), words) in ROOM_CHECKS.iter().zip(&results) {
        println!("{name}: {words:?} of 8 for breaks of {BREAKS:?} ms");
    }
    assert_eq!(results.concat().iter().sum::<usize>(), 0);
}

// On its own thread.

#[tokio::test(flavor = "multi_thread")]
async fn a_conversation_runs_and_ends_on_its_own_thread() {
    let (audio, end) = room_audio(RATE);
    let (events, mut happened) = tokio::sync::mpsc::unbounded_channel();
    let speakers: Arc<Mutex<Speakers>> = Arc::default();
    let host = ConversationHost {
        transcribe: Arc::new(Arc::new(FakeSpeechModel {
            open: watch::channel(true).0,
            fails: Mutex::new(false),
            read: recognise,
            ending: Mutex::new(""),
            longest_ms: AtomicUsize::new(0),
        })),
        synthesize: Arc::new(Arc::new(FakeVoice::default())),
        judge: Arc::new(FakeJudge {
            score: Mutex::new(Ok(1.0)),
            closed: Mutex::new(false),
            opened: Condvar::new(),
            asked: AtomicUsize::new(0),
        }),
        output: Box::new(FakeOutput(Arc::clone(&speakers))),
        events: Arc::new(move |event| events.send(short(&event)).unwrap()),
    };
    let options = ConversationOptions {
        echo: EchoMode::Upstream,
        take_turns: false,
    };
    let conversation = Conversation::start(SESSION, options, host, end).unwrap();
    let (words, wav, _) = test_room::CLIPS[1];
    let mut said = vec![0.0; SECOND];
    said.extend(test_room::samples(wav));
    said.extend([0.0; SECOND]);
    for block in said.chunks(320) {
        while audio.mic.waiting.load(Ordering::Relaxed) > SECOND {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        audio.mic(block.to_vec());
    }
    let mut next = async || {
        let event = tokio::time::timeout(Duration::from_secs(20), happened.recv());
        event.await.unwrap()
    };
    for event in ["started", "user speaks", "user stops", words] {
        assert_eq!(next().await.as_deref(), Some(event));
    }
    conversation.say(1, "100".into());
    while speakers.lock().unwrap().sentences.is_empty() {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    audio.playing(1);
    audio.played(1);
    audio.speech_stopped(0);
    for event in ["1 begins", "1 ends", "idle"] {
        assert_eq!(next().await.as_deref(), Some(event));
    }
    drop(conversation);
    assert_eq!(next().await.as_deref(), Some("stopped: User"));
    // The thread is gone, and everything it held with it.
    assert_eq!(next().await, None);
    audio.mic(vec![0.0; 320]);
}

#[test]
fn audio_that_piles_up_is_dropped_and_counted() {
    let (audio, end) = room_audio(1000);
    audio.mic(vec![0.0; 5000]);
    audio.mic(vec![0.0; 300]);
    audio.mic(vec![0.0; 200]);
    let Ok(Input::Mic(first)) = end.from.try_recv() else {
        panic!("the first block always fits");
    };
    assert_eq!((first.samples.len(), first.lost), (5000, 0));
    assert!(end.from.try_recv().is_err());
    end.mic.leave(&first);
    audio.mic(vec![0.0; 10]);
    let Ok(Input::Mic(next)) = end.from.try_recv() else {
        panic!("there is room again");
    };
    assert_eq!((next.samples.len(), next.lost), (10, 500));
}

/// Also needs the recordings.
#[test]
#[ignore]
fn an_echo_that_begins_in_a_real_room_is_mostly_its_own() {
    let replay = |(name, delay_ms): (&'static str, i64)| {
        let recording = room_check(name);
        let room = recording.quiet_room().iter().copied();
        let mut told = String::new();
        let mut words = vec![];
        for from in (2 * SECOND..20 * SECOND).step_by(2 * SECOND + 3200) {
            let mut later = recording.clone();
            let headphones = room.clone().cycle().zip(&mut later.mic[..from]);
            headphones.for_each(|(quiet, mic)| *mic = quiet);
            let replayed = later.replay(Box::new(EchoCanceller::new()), delay_ms, 1);
            let begins = from as f32 / RATE as f32;
            told += &format!("{name}, an echo from {begins} s on: {replayed}\n");
            words.push(replayed.words());
        }
        (told, words)
    };
    let results = std::thread::scope(|threads| {
        let running = ROOM_CHECKS.map(|r| threads.spawn(move || replay(r)));
        running.map(|thread| thread.join().unwrap())
    });
    let told: String = results.iter().map(|(told, _)| told.as_str()).collect();
    println!("{told}");
    // 7 of these 45 let one phrase through, and 24 of 120. None let more.
    let words = results.into_iter().flat_map(|(_, words)| words);
    let through: Vec<usize> = words.filter(|w| *w > 0).collect();
    assert!(through.iter().all(|w| *w == 1) && through.len() <= 9);
}
