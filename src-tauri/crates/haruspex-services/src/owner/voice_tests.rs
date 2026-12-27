//! A page in a room made of numbers, on a clock that the test turns. The
//! conversation engine is the real one; what hears, judges and speaks isn't.

use super::*;
use std::sync::atomic::AtomicUsize;

use axum::extract::ws::Message;
use futures_util::FutureExt;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::voice::segmenter::FRAME;
use crate::voice::sinc::SincResampler;
use crate::voice::speech::SPEECH_RATE;
use crate::voice::test_room::{recognise, samples as clip, Noise, CLIPS};
use crate::wav::wav_from_pcm16;

/// Milliseconds in a frame of the page's microphone.
const STEP: usize = 20;
/// Some of the clips, by their place in `CLIPS`.
const QUESTION: usize = 0;
const CORRECTION: usize = 1;

struct Ears;

impl Transcribe for Ears {
    fn transcribe(&self, wav: Vec<u8>) -> BoxFuture<Result<String, String>> {
        Box::pin(async move { Ok(recognise(&wav)) })
    }
}

/// Finds a turn over once a whole clip was said: some have a pause in them.
struct Judge;

impl TurnJudge for Judge {
    fn finished(&self, audio: &[f32]) -> Result<f32, String> {
        let words = recognise(&wav_from_pcm16(&pcm16(audio), RATE));
        Ok(if words.starts_with("unknown") {
            0.0
        } else {
            1.0
        })
    }
}

/// Speaks a script: `2` is the third clip, and `_300` is 300 ms of silence.
struct Voice {
    gain: f32,
    begun: AtomicUsize,
}

impl Voice {
    fn new(gain: f32) -> Arc<Self> {
        let begun = AtomicUsize::new(0);
        Arc::new(Self { gain, begun })
    }
}

impl Synthesize for Voice {
    fn stream(&self, text: String, mut on: SampleSink) -> BoxFuture<Result<(), String>> {
        self.begun.fetch_add(1, Ordering::Relaxed);
        let gain = self.gain;
        Box::pin(async move {
            for part in text.split_whitespace() {
                let mut sound = vec![];
                match part.strip_prefix('_') {
                    Some(ms) => sound.resize(24 * ms.parse::<usize>().unwrap(), 0.0),
                    None => {
                        let clip = clip(CLIPS[part.parse::<usize>().unwrap()].1);
                        SincResampler::new(RATE, SPEECH_RATE).push(&clip, &mut sound);
                    }
                }
                sound.iter_mut().for_each(|s| *s *= gain);
                sound.chunks(2000).for_each(|some| on(some.to_vec()));
            }
            Ok(())
        })
    }
}

/// A sentence that the page has.
struct Sentence {
    id: u32,
    left: VecDeque<f32>,
    whole: bool,
    /// All that came of it.
    came: usize,
}

struct Page {
    talk: JoinHandle<Result<(), String>>,
    orders: mpsc::Sender<FromPage>,
    to_page: ToPage,
    engine: RoomAudio,
    voice: Arc<Voice>,
    speechless: Arc<Notify>,
    /// What the conversation has told, shortened.
    told: Vec<String>,
    sentences: VecDeque<Sentence>,
    paused: bool,
    /// The sentence whose `played` was sent last.
    playing: Option<u32>,
    /// The loudest sample that was played so far.
    loudest: f32,
    /// Milliseconds since it went quiet, until it has said so.
    quiet_for: Option<usize>,
    /// How long it takes to say so; none for a page that never does.
    says_silent_after: Option<usize>,
    /// How much of its speech the browser leaves in the microphone.
    leak: f32,
    to_mic: SincResampler,
    /// What the user is about to say.
    user: VecDeque<f32>,
    /// How loud the room is.
    room: f32,
    /// Samples that the microphone has heard.
    heard: usize,
    noise: Noise,
}

impl Page {
    fn new(take_turns: bool) -> Self {
        Self::with(take_turns, 1.0)
    }

    fn with(take_turns: bool, voice_gain: f32) -> Self {
        let (orders, from_page) = mpsc::channel(64);
        let (room, room_end) = room_audio(RATE);
        let to_page = ToPage::new();
        let voice = Voice::new(voice_gain);
        let speechless = Arc::new(Notify::new());
        let gear = Gear {
            transcribe: Arc::new(Ears),
            synthesize: Arc::<Voice>::clone(&voice),
            judge: Arc::new(Judge),
            speechless: Arc::clone(&speechless),
        };
        let channels = VoiceChannels {
            take_turns,
            from_page,
            to_page: to_page.clone(),
        };
        let engine = room.clone();
        Self {
            talk: tokio::spawn(talk(1, gear, channels, (room, room_end))),
            orders,
            to_page,
            engine,
            voice,
            speechless,
            told: vec![],
            sentences: VecDeque::new(),
            paused: false,
            playing: None,
            loudest: 0.0,
            quiet_for: None,
            says_silent_after: Some(0),
            leak: 0.0,
            to_mic: SincResampler::new(SPEECH_RATE, RATE),
            user: VecDeque::new(),
            room: 0.0005,
            heard: 0,
            noise: Noise(1),
        }
    }

    fn order(&self, order: VoiceOrder) {
        self.orders.try_send(FromPage::Order(order)).unwrap();
    }

    fn say(&self, id: u32, script: &str) {
        let text = script.into();
        self.order(VoiceOrder::Say { id, text });
    }

    fn hears(&mut self, message: Message) {
        let text = match message {
            Message::Binary(bytes) => {
                let id = u32::from_le_bytes(bytes[..4].try_into().unwrap());
                let sound = samples(&bytes[4..]);
                if self.sentences.back().is_none_or(|s| s.id != id) {
                    self.sentences.push_back(Sentence {
                        id,
                        left: VecDeque::new(),
                        whole: false,
                        came: 0,
                    });
                }
                let sentence = self.sentences.back_mut().unwrap();
                sentence.came += sound.len();
                sentence.left.extend(sound);
                return;
            }
            Message::Text(text) => text,
            other => panic!("{other:?}"),
        };
        let told: Value = serde_json::from_str(&text).unwrap();
        let id = &told["id"];
        let short = match told["type"].as_str().unwrap() {
            "output" => {
                match told["action"].as_str().unwrap() {
                    "pause" => self.paused = true,
                    "resume" => {
                        self.paused = false;
                        self.playing = None;
                    }
                    "clear" => {
                        self.sentences.clear();
                        self.playing = None;
                    }
                    "end" => {
                        let sentence = self.sentences.iter_mut().find(|s| s.id == *id);
                        sentence.unwrap().whole = true;
                    }
                    other => panic!("{other}"),
                }
                return;
            }
            "UserSpeaking" => return,
            "Speaking" => format!("{id} begins"),
            "Spoken" => format!("{id} ends"),
            "SpeechIdle" => "idle".into(),
            "Utterance" if told["interrupted"] == true => {
                format!("{} (interrupts)", told["text"].as_str().unwrap())
            }
            "Utterance" => told["text"].as_str().unwrap().into(),
            "Dismissed" if told["own"] == true => "own voice".into(),
            "Dismissed" => "nothing".into(),
            "Error" => format!("{id} fails: {}", told["message"].as_str().unwrap()),
            "Stopped" => format!("stopped: {}", told["reason"].as_str().unwrap()),
            other => other.to_lowercase(),
        };
        self.told.push(short);
    }

    /// The speakers' next step, and what the page says of it.
    fn plays(&mut self) -> Vec<f32> {
        let mut out = vec![];
        while out.len() < STEP * 24 && !self.paused {
            let Some(sentence) = self.sentences.front_mut() else {
                break;
            };
            let id = sentence.id;
            if let Some(sample) = sentence.left.pop_front() {
                out.push(sample);
                if self.playing.replace(id) != Some(id) {
                    self.order(VoiceOrder::Played { id, done: false });
                }
            } else if sentence.whole {
                self.sentences.pop_front();
                self.order(VoiceOrder::Played { id, done: true });
            } else {
                break;
            }
        }
        if !out.is_empty() {
            self.quiet_for = Some(0);
        } else if let Some(ms) = self.quiet_for {
            self.quiet_for = Some(ms + STEP);
            if self.says_silent_after.is_some_and(|after| ms >= after) {
                self.quiet_for = None;
                self.order(VoiceOrder::Silent { latency_ms: 0.0 });
            }
        }
        self.loudest = out.iter().fold(self.loudest, |most, s| s.abs().max(most));
        out.resize(STEP * 24, 0.0);
        out
    }

    async fn step(&mut self) {
        while let Some(message) = self.to_page.next().now_or_never() {
            self.hears(message);
        }
        let played = self.plays();
        let mut heard = vec![];
        self.to_mic.push(&played, &mut heard);
        for sample in &mut heard {
            let user = self.user.pop_front().unwrap_or_default();
            *sample = *sample * self.leak + user + self.room * self.noise.next();
        }
        self.heard += heard.len();
        self.orders
            .try_send(FromPage::Audio(pcm16(&heard).into()))
            .unwrap();
        tokio::time::advance(Duration::from_millis(STEP as u64)).await;
        let slow = std::time::Instant::now() + Duration::from_secs(20);
        while self.orders.capacity() < self.orders.max_capacity() || !self.engine.mic_is_taken() {
            assert!(std::time::Instant::now() < slow, "{:?}", self.told);
            tokio::task::yield_now().await;
        }
        // What is judged and written down elsewhere takes a moment too.
        std::thread::sleep(Duration::from_micros(200));
    }

    async fn quiet(&mut self, ms: usize) {
        for _ in 0..ms / STEP {
            self.step().await;
        }
    }

    async fn until(&mut self, what: impl Fn(&Self) -> bool) {
        let slow = std::time::Instant::now() + Duration::from_secs(20);
        while !what(self) {
            assert!(std::time::Instant::now() < slow, "{:?}", self.told);
            self.step().await;
        }
    }

    /// Until `what` was told, which is all that was since the last time.
    async fn tells<const N: usize>(&mut self, what: [&str; N]) {
        self.until(|page| page.told.len() >= N).await;
        assert_eq!(std::mem::take(&mut self.told), what);
    }

    /// Speech gets into the microphone until the page has paused for it.
    async fn leaks(&mut self, leak: f32) {
        self.leak = leak;
        self.until(|page| page.paused).await;
        self.leak = 0.0;
    }

    fn user_says(&mut self, which: usize) -> &'static str {
        let (words, wav, _) = CLIPS[which];
        // `recognise` compares whole frames.
        let early = (self.heard + self.user.len()).next_multiple_of(FRAME) - self.heard;
        self.user.resize(early, 0.0);
        self.user.extend(clip(wav));
        words
    }

    /// The user has said something once, so their voice is known.
    async fn is_known(&mut self) {
        self.quiet(500).await;
        // Taking turns from the start says so.
        self.told.retain(|told| told != "takingturns");
        let words = self.user_says(QUESTION);
        self.tells(["started", words]).await;
    }
}

/// An echo that a browser leaves behind.
const LEAK: f32 = 0.1;

#[tokio::test(start_paused = true)]
async fn what_the_user_says_arrives_and_what_haruspex_says_plays() {
    let mut page = Page::new(false);
    page.quiet(500).await;
    page.tells(["started"]).await;
    for which in 0..CLIPS.len() {
        let words = page.user_says(which);
        page.tells([words]).await;
        page.quiet(1000).await;
    }
    page.say(7, "0 _100 1");
    page.until(|page| !page.sentences.is_empty()).await;
    page.until(|page| page.sentences[0].whole).await;
    let long = (clip(CLIPS[0].1).len() + clip(CLIPS[1].1).len()) * 3 / 2 + 2400;
    let came = page.sentences[0].came;
    // The 200 ms of quiet at its end may be cut.
    assert!((long - 5000..=long).contains(&came), "{came} of {long}");
    page.tells(["7 begins", "7 ends", "idle"]).await;

    // The page leaves.
    let Page { talk, orders, .. } = page;
    drop(orders);
    assert_eq!(talk.await.unwrap(), Ok(()));
}

#[tokio::test(start_paused = true)]
async fn a_microphone_of_zeros_is_told_of_and_one_with_a_trace_of_sound_is_not() {
    let mut page = Page::new(false);
    page.room = 0.0;
    page.tells(["started", "nosound"]).await;
    page.quiet(10_000).await;
    // What the page sends of a very quiet room: the smallest sample, once in 20 ms.
    let trace = std::iter::once(1.5 / 32768.0).chain([0.0; 319]);
    page.user.extend(trace.cycle().take(10 * RATE as usize));
    page.quiet(10_000).await;
    assert!(page.told.is_empty(), "{:?}", page.told);
    page.tells(["nosound"]).await;
}

#[tokio::test(start_paused = true)]
async fn a_leak_in_the_second_sentence_is_not_judged_by_the_silence_after_the_first() {
    let mut page = Page::new(false);
    page.is_known().await;
    page.say(1, "1");
    page.tells(["1 begins", "1 ends", "idle"]).await;
    page.quiet(1000).await;
    page.say(2, "0 1 0");
    page.tells(["2 begins"]).await;
    page.leaks(LEAK).await;
    page.tells(["own voice", "2 ends", "idle"]).await;
}

#[tokio::test(start_paused = true)]
async fn each_leak_in_a_sentence_is_judged_by_its_own_silence() {
    for late in [0, 300] {
        let mut page = Page::new(false);
        page.says_silent_after = Some(late);
        page.is_known().await;
        page.say(1, "0 1 0 1 0 1 0 1");
        page.tells(["1 begins"]).await;
        for _ in 0..2 {
            page.leaks(LEAK).await;
            page.tells(["own voice"]).await;
            page.quiet(2500).await;
            assert!(!page.paused);
        }
        page.tells(["1 ends", "idle"]).await;
    }
}

#[tokio::test(start_paused = true)]
async fn words_over_speech_wait_for_an_answer() {
    let mut page = Page::new(false);
    page.is_known().await;
    page.say(1, "0 1 0 1 0 1");
    page.tells(["1 begins"]).await;
    let interrupted = page.user_says(CORRECTION).to_string() + " (interrupts)";
    page.tells([&interrupted]).await;
    page.quiet(3000).await;
    assert!(page.paused);
    page.order(VoiceOrder::Resume);
    page.tells(["1 ends", "idle"]).await;
}

#[tokio::test(start_paused = true)]
async fn a_leak_late_in_a_second_sentence_without_a_gap_is_judged() {
    let mut page = Page::new(false);
    // Else the end of the first one would count as its silence.
    page.says_silent_after = None;
    page.is_known().await;
    page.say(1, "1");
    page.say(2, "0 1 0 1 0");
    page.tells(["1 begins", "1 ends", "2 begins"]).await;
    page.quiet(4500).await;
    page.says_silent_after = Some(0);
    page.leaks(LEAK).await;
    page.tells(["own voice", "2 ends", "idle"]).await;
}

#[tokio::test(start_paused = true)]
async fn a_page_that_never_says_it_is_quiet_is_heard_two_seconds_later() {
    for take_turns in [false, true] {
        let mut page = Page::new(take_turns);
        page.says_silent_after = None;
        page.is_known().await;
        page.say(1, "0");
        page.tells(["1 begins", "1 ends", "idle"]).await;
        page.quiet(2500).await;
        let words = page.user_says(CORRECTION);
        page.tells([words]).await;
    }
}

#[tokio::test(start_paused = true)]
async fn what_was_dropped_is_never_spoken_and_leaves_it_listening() {
    let mut page = Page::new(true);
    page.says_silent_after = None;
    page.is_known().await;
    page.say(1, "0 1 0 1");
    page.tells(["1 begins"]).await;
    page.order(VoiceOrder::Hush);
    page.until(|page| page.sentences.is_empty()).await;
    // Of what it had already played when the order came.
    page.order(VoiceOrder::Played { id: 1, done: false });
    page.order(VoiceOrder::Played { id: 1, done: true });
    page.quiet(2500).await;
    let words = page.user_says(CORRECTION);
    page.tells(["idle", words]).await;
}

#[tokio::test(start_paused = true)]
async fn a_sentence_counts_as_spoken_only_when_all_of_it_was_sent() {
    let mut page = Page::new(false);
    page.quiet(100).await;
    page.say(1, "0");
    page.order(VoiceOrder::Played { id: 1, done: true });
    page.order(VoiceOrder::Played { id: 9, done: true });
    page.tells(["started", "1 begins", "1 ends", "idle"]).await;
}

#[tokio::test(start_paused = true)]
async fn a_hold_as_long_as_ten_minutes_ends_when_the_page_says_so() {
    let mut page = Page::new(false);
    page.is_known().await;
    page.order(VoiceOrder::Hold { on: true });
    page.tells(["held"]).await;
    page.user_says(CORRECTION);
    // In steps of a minute, since nothing looks at the audio.
    for _ in 0..10 {
        tokio::time::advance(Duration::from_secs(60)).await;
        page.quiet(1000).await;
    }
    assert_eq!(page.told, Vec::<String>::new());
    page.order(VoiceOrder::Hold { on: false });
    page.tells(["held"]).await;
    page.quiet(500).await;
    let words = page.user_says(QUESTION);
    page.tells([words]).await;
}

#[tokio::test(start_paused = true)]
async fn a_sentence_too_long_to_speak_is_refused_whole() {
    let mut page = Page::new(false);
    page.say(1, &"0".repeat(MOST_CHARS + 1));
    let why = "1 fails: This sentence is too long to be spoken.";
    page.tells([why, "started"]).await;
    assert_eq!(page.voice.begun.load(Ordering::Relaxed), 0);
}

#[tokio::test(start_paused = true)]
async fn it_ends_when_nothing_can_speak() {
    let mut page = Page::new(false);
    page.tells(["started"]).await;
    page.speechless.notify_one();
    assert_eq!(page.talk.await.unwrap(), Ok(()));
    let end = page.to_page.next().await;
    page.told.clear();
    let told: Value = serde_json::from_str(end.to_text().unwrap()).unwrap();
    assert_eq!(
        (&told["type"], &told["reason"]),
        (&"Stopped".into(), &"Speech".into())
    );
}

#[tokio::test(start_paused = true)]
async fn two_pages_hear_only_their_own() {
    let mut ann = Page::with(false, 1.0);
    let mut bob = Page::with(false, 0.25);
    let words = ann.user_says(QUESTION);
    for sentence in [None, Some("1")] {
        for (page, id) in [(&mut ann, 1), (&mut bob, 2)] {
            if let Some(script) = sentence {
                page.say(id, script);
            }
        }
        for _ in 0..200 {
            ann.step().await;
            bob.step().await;
        }
    }
    assert_eq!(ann.told, ["started", words, "1 begins", "1 ends", "idle"]);
    assert_eq!(bob.told, ["started", "2 begins", "2 ends", "idle"]);
    let ratio = ann.loudest / bob.loudest;
    assert!((3.9..4.1).contains(&ratio), "{ratio}");
}

#[tokio::test(start_paused = true)]
async fn the_next_sentence_waits_while_five_seconds_are_unsent() {
    let voice = Voice::new(1.0);
    let to_page = ToPage::new();
    let as_it_goes = AsItGoes {
        voice: Arc::<Voice>::clone(&voice),
        to_page: to_page.clone(),
    };
    let speak = |id: u32, text: &str| {
        let to_page = to_page.clone();
        let on = move |sound: Vec<f32>| to_page.play(id, &pcm16(&sound));
        as_it_goes.stream(text.into(), Box::new(on))
    };
    // One that has begun is made whole, however long.
    speak(1, "_9000").await.unwrap();
    let mut second = tokio::spawn(speak(2, "_1000"));
    let waits = tokio::time::timeout(Duration::from_secs(60), &mut second).await;
    assert!(waits.is_err());
    assert_eq!(voice.begun.load(Ordering::Relaxed), 1);
    while voice.begun.load(Ordering::Relaxed) == 1 {
        let _ = to_page.next().await;
        tokio::task::yield_now().await;
    }
    second.await.unwrap().unwrap();
}

#[test]
fn each_user_has_their_own_language_and_voice() {
    use haruspex_core::settings::{
        personal::put_personal_keys, put_section_value, SettingsSection,
    };
    let media = SettingsSection::Media;
    let instance = InstanceDb::open_in_memory();
    let shared =
        serde_json::json!({ "speechModel": "large-v3-turbo", "conversationVoice": "alba" });
    put_section_value(&instance, media, &shared).unwrap();
    let (ann, bob) = (UserDb::open_in_memory(), UserDb::open_in_memory());
    let anns = serde_json::json!({
        "conversationVoice": "kokoro",
        "ttsVoice": "bf_emma",
        "speechLanguage": "fr"
    });
    put_personal_keys(&instance, &ann, media, &anns).unwrap();
    let ann = wanted(&instance, &ann);
    assert_eq!(
        (ann.voice.as_str(), ann.kokoro.as_str()),
        ("kokoro", "bf_emma")
    );
    assert_eq!(ann.hears.language, "fr");
    assert_eq!(ann.hears.model, SpeechModel::LargeV3Turbo);
    let bob = wanted(&instance, &bob);
    assert_eq!(
        (bob.kokoro.as_str(), bob.hears.language.as_str()),
        ("af_heart", "en")
    );
    assert_ne!(bob.voice, "kokoro");
    assert_eq!(bob.hears.model, SpeechModel::LargeV3Turbo);
}

// The reckoning of what the page plays, by itself.

/// What a page has after `0` was sent whole and `1` in part.
fn two_sent() -> (Playback, Instant) {
    let mut playback = Playback::default();
    playback.play(0);
    playback.end(0);
    playback.play(1);
    (playback, Instant::now())
}

#[tokio::test]
async fn a_done_is_believed_once_and_only_of_what_was_sent_whole() {
    let (mut playback, now) = two_sent();
    assert!(!playback.is_done(1, now));
    assert!(!playback.is_done(2, now));
    assert!(playback.is_done(0, now));
    assert!(!playback.is_done(0, now));
    // The other is still to come.
    assert_eq!(playback.quiet_at, None);
    playback.end(1);
    assert!(playback.is_done(1, now));
    assert_eq!(playback.quiet_at, Some(now + QUIET_WITHIN));
}

#[tokio::test]
async fn it_counts_as_quiet_two_seconds_after_the_first_reason() {
    let (mut playback, now) = two_sent();
    playback.pause(now);
    let later = now + Duration::from_secs(1);
    playback.clear(later);
    assert!(!playback.counts_as_quiet(later));
    assert!(playback.counts_as_quiet(now + QUIET_WITHIN));
    assert!(!playback.counts_as_quiet(now + QUIET_WITHIN), "told twice");
    // The page's own word comes late, and is exact.
    assert!(playback.is_silent());
    assert!(!playback.is_silent());
}

#[tokio::test]
async fn silence_counts_only_for_speech_that_could_be_heard() {
    let mut playback = Playback::default();
    assert!(!playback.is_silent());
    playback.play(1);
    assert!(playback.is_silent());
    // It goes on.
    assert!(playback.sounds(1, Instant::now()));
    assert!(playback.is_silent());
    let now = Instant::now();
    playback.pause(now);
    assert_eq!(playback.quiet_at, None, "it was quiet");
    // What comes while it is paused isn't heard.
    playback.play(1);
    assert!(!playback.is_silent());
    playback.resume();
    assert!(playback.is_silent());
}

#[tokio::test]
async fn a_page_that_plays_what_it_was_to_drop_is_not_believed() {
    let (mut playback, now) = two_sent();
    playback.clear(now);
    assert!(!playback.sounds(0, now));
    assert_eq!(playback.quiet_at, Some(now + QUIET_WITHIN));
    // One that began before it heard of a pause goes quiet for that.
    playback.play(3);
    playback.pause(now);
    let later = now + Duration::from_secs(1);
    assert!(playback.sounds(3, later));
    assert_eq!(playback.quiet_at, Some(later + QUIET_WITHIN));
}
