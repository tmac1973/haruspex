//! Turns what the microphone hears into scored 16 ms frames without
//! Haruspex's own voice in them.

use super::alike::{self, Alike};
use super::echo::{self, Cleaned, EchoCanceller, RATE};
use super::segmenter::{FRAME, VOICE_THRESHOLD};
use super::self_echo::{power, MS};
use super::sinc::SincResampler;
use super::Detector;
use std::collections::VecDeque;
use std::ops::Range;

/// A sample below this is silence (-60 dBFS). Kokoro ends a sentence with
/// about half a second of it.
pub const SILENCE: f32 = 0.001;
/// How much of both sides is kept: an utterance may be judged 3 s after its
/// last word, and is compared with what was played up to a second before that.
const KEPT: usize = 5 * RATE as usize;

/// What takes the echo out. [`EchoCanceller`] does; tests have their own.
pub trait Cancel {
    fn render(&mut self, samples: &[f32]);
    fn capture(&mut self, frame: &[f32; echo::FRAME]) -> Cleaned;
    fn delay_ms(&self) -> i64;
}

impl Cancel for EchoCanceller {
    fn render(&mut self, samples: &[f32]) {
        self.render(samples);
    }
    fn capture(&mut self, frame: &[f32; echo::FRAME]) -> Cleaned {
        self.capture(frame)
    }
    fn delay_ms(&self) -> i64 {
        self.stats().delay_ms.into()
    }
}

/// What tells voice from noise. [`Detector`] does.
pub trait HearVoice {
    fn voice(&mut self, frame: &[f32; FRAME]) -> bool;
    fn reset(&mut self);
}

impl HearVoice for Box<Detector> {
    fn voice(&mut self, frame: &[f32; FRAME]) -> bool {
        self.predict_f32(frame) >= VOICE_THRESHOLD
    }
    fn reset(&mut self) {
        Detector::reset(self);
    }
}

/// Where in a [`Frame`] there is a voice.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Voice {
    pub mic: bool,
    pub clean: bool,
    pub strict: bool,
}

pub struct Frame {
    /// Its first sample, on the microphone's clock at 16 kHz.
    pub at: i64,
    pub mic: [f32; FRAME],
    /// To write down; see [`Cleaned`].
    pub gentle: [f32; FRAME],
    pub clean: [f32; FRAME],
    pub voice: Voice,
    /// Some of it never got here.
    pub lost: bool,
    /// The power of what was playing when this sound left the speakers.
    pub played: f32,
}

pub struct Ears {
    canceller: Option<Box<dyn Cancel>>,
    /// For `mic`, `clean` and `strict`. Each remembers what it heard.
    detectors: [Box<dyn HearVoice>; 3],
    from_mic: SincResampler,
    from_speech: SincResampler,
    /// At 16 kHz and not yet through the canceller.
    raw: Vec<f32>,
    mic: Vec<f32>,
    gentle: Vec<f32>,
    clean: Vec<f32>,
    strict: Vec<f32>,
    /// Where these four start.
    at: i64,
    /// Where samples are missing, if any of `mic` or what follows is.
    gap: Range<i64>,
    /// The last of what the speakers were given.
    played: VecDeque<f32>,
    /// The last of what the microphone heard, up to the end of `mic`.
    heard: VecDeque<f32>,
    alike: Alike,
    last_sound: Option<i64>,
    sound: usize,
    deaf: bool,
}

impl Ears {
    /// Without a canceller, the audio comes with the echo already taken out.
    pub fn new(
        mic_rate: u32,
        speech_rate: u32,
        canceller: Option<Box<dyn Cancel>>,
        detectors: [Box<dyn HearVoice>; 3],
    ) -> Self {
        Self {
            canceller,
            detectors,
            from_mic: SincResampler::new(mic_rate, RATE),
            from_speech: SincResampler::new(speech_rate, RATE),
            raw: Vec::new(),
            mic: Vec::new(),
            gentle: Vec::new(),
            clean: Vec::new(),
            strict: Vec::new(),
            at: 0,
            gap: 0..0,
            played: std::iter::repeat_n(0.0, KEPT).collect(),
            heard: std::iter::repeat_n(0.0, KEPT).collect(),
            alike: Alike::new(),
            last_sound: None,
            sound: 0,
            deaf: false,
        }
    }

    /// Where the next sample of the microphone goes.
    pub fn now(&self) -> i64 {
        self.at + (self.mic.len() + self.raw.len()) as i64
    }

    /// Where the next frame starts.
    pub fn next_at(&self) -> i64 {
        self.at
    }

    /// What the speakers were given, silence too, after `lost` samples that
    /// didn't get here.
    pub fn speakers(&mut self, samples: &[f32], lost: usize) {
        let mut played = Vec::new();
        self.from_speech.push(&vec![0.0; lost], &mut played);
        self.from_speech.push(samples, &mut played);
        if lost > 0 || played.iter().any(|s| s.abs() >= SILENCE) {
            self.last_sound = Some(self.now());
            self.sound += played.len();
        }
        if let Some(canceller) = &mut self.canceller {
            canceller.render(&played);
        }
        self.played.extend(played);
        self.played.drain(..self.played.len() - KEPT);
    }

    /// What the microphone heard, after `lost` samples that didn't get here.
    pub fn mic(&mut self, samples: &[f32], lost: usize) {
        if lost > 0 {
            // Silence in their place keeps both sides of the canceller in step.
            let from = self.now();
            self.from_mic.push(&vec![0.0; lost], &mut self.raw);
            let older = (self.gap.end > self.at).then_some(self.gap.start);
            self.gap = older.unwrap_or(from)..self.now();
        }
        self.from_mic.push(samples, &mut self.raw);
        let (frames, _) = self.raw.as_chunks::<{ echo::FRAME }>();
        for frame in frames {
            let heard = frame.map(echo::in_range);
            self.mic.extend(heard);
            let cleaned = match &mut self.canceller {
                Some(canceller) => canceller.capture(&heard),
                None => Cleaned::same(heard),
            };
            self.gentle.extend(cleaned.gentle);
            self.clean.extend(cleaned.clean);
            self.strict.extend(cleaned.strict);
        }
        let whole = self.raw.len() / echo::FRAME * echo::FRAME;
        self.heard
            .extend(self.raw.drain(..whole).map(echo::in_range));
        self.heard.drain(..self.heard.len() - KEPT);
    }

    /// The next frame, once it is complete. When `deaf`, nobody asks whether
    /// it holds a voice.
    pub fn next(&mut self, deaf: bool) -> Option<Frame> {
        let mic = *self.mic.first_chunk::<FRAME>()?;
        let gentle = *self.gentle.first_chunk::<FRAME>()?;
        let clean = *self.clean.first_chunk::<FRAME>()?;
        let strict = self.strict.first_chunk::<FRAME>()?;
        // The detectors remember the last frames, which they haven't heard now.
        if self.deaf && !deaf {
            self.detectors.iter_mut().for_each(|d| d.reset());
        }
        self.deaf = deaf;
        let [in_mic, in_clean, in_strict] = &mut self.detectors;
        let voice = if deaf {
            Voice::default()
        } else {
            Voice {
                mic: in_mic.voice(&mic),
                clean: in_clean.voice(&clean),
                strict: in_strict.voice(strict),
            }
        };
        let end = self.at + FRAME as i64;
        let frame = Frame {
            at: self.at,
            mic,
            gentle,
            clean,
            voice,
            lost: self.gap.start < end && self.gap.end > self.at,
            played: self.played_at(end),
        };
        let sides = [&mut self.mic, &mut self.gentle, &mut self.clean];
        for side in sides.into_iter().chain([&mut self.strict]) {
            side.drain(..FRAME);
        }
        self.at = end;
        Some(frame)
    }

    /// The power of the frame that reached the microphone until `end`, when
    /// it left the speakers.
    fn played_at(&self, end: i64) -> f32 {
        let back = self.now() - end + self.delay_ms() * MS;
        let end = self.played.len().saturating_sub(back.max(0) as usize);
        let frame = self.played.range(end.saturating_sub(FRAME)..end);
        power(&frame.copied().collect::<Vec<_>>())
    }

    /// How much the sound that the microphone heard until `end` is like what
    /// was played before; see [`Alike::score`].
    pub fn alike(&self, end: i64) -> f32 {
        let until = |kept: &VecDeque<f32>, back: i64, long: usize| {
            let end = kept.len().saturating_sub(back.max(0) as usize).max(long);
            kept.range(end - long..end).copied().collect::<Vec<f32>>()
        };
        let after = self.at + self.mic.len() as i64 - end;
        let heard = until(&self.heard, after, alike::HEARD);
        let played = until(&self.played, self.now() - end, alike::PLAYED);
        let heard = heard.first_chunk().expect("as long as asked for");
        let played = played.first_chunk().expect("as long as asked for");
        self.alike.score(heard, played)
    }

    /// How long the canceller finds a sound takes from the speakers to the
    /// microphone. 0 until it knows, or when there is no echo.
    pub fn delay_ms(&self) -> i64 {
        let delay = self.canceller.as_ref().map(|c| c.delay_ms());
        delay.unwrap_or_default().max(0)
    }

    /// When the speakers were last given a sound.
    pub fn last_sound(&self) -> Option<i64> {
        self.last_sound
    }

    /// How much sound they have been given, in ms.
    pub fn sound_ms(&self) -> i64 {
        self.sound as i64 / MS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hears a voice in anything loud, and notes how often it was reset.
    #[derive(Default)]
    struct Loudness(std::rc::Rc<std::cell::Cell<usize>>);

    impl HearVoice for Loudness {
        fn voice(&mut self, frame: &[f32; FRAME]) -> bool {
            power(frame) > 1e-3
        }
        fn reset(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }

    fn detectors() -> [Box<dyn HearVoice>; 3] {
        std::array::from_fn(|_| Box::<Loudness>::default() as _)
    }

    fn ears() -> Ears {
        Ears::new(RATE, RATE, None, detectors())
    }

    fn frames(ears: &mut Ears) -> Vec<Frame> {
        std::iter::from_fn(|| ears.next(false)).collect()
    }

    #[test]
    fn frames_come_out_whole_and_in_place() {
        let mut ears = ears();
        let mut got = vec![];
        for (i, chunk) in [100, 500, 7, 1000].into_iter().enumerate() {
            ears.mic(&vec![0.1 * i as f32; chunk], 0);
            got.extend(frames(&mut ears));
        }
        let at: Vec<i64> = got.iter().map(|f| f.at).collect();
        assert_eq!(at, [0, 256, 512, 768, 1024, 1280]);
        assert_eq!(ears.now(), 1607);
        assert_eq!(got[0].clean[99], 0.0);
        assert_eq!(got[0].clean[100], 0.1);
        assert!(!got[0].lost);
    }

    #[test]
    fn a_gap_is_silence_in_the_frames_it_touches() {
        let mut ears = ears();
        ears.mic(&[0.5; 300], 0);
        ears.mic(&[0.5; 1000], 300);
        ears.mic(&[0.5; 1000], 0);
        let got = frames(&mut ears);
        let lost: Vec<i64> = got.iter().filter(|f| f.lost).map(|f| f.at).collect();
        assert_eq!(lost, [256, 512]);
        assert_eq!(got[1].clean[44..], [0.0; 212]);
        assert_eq!(got[2].clean[87], 0.0);
        assert_eq!(got[2].clean[88], 0.5);
    }

    #[test]
    fn two_gaps_in_one_frame_are_both_noticed() {
        let mut ears = ears();
        ears.mic(&[0.5; 10], 200);
        ears.mic(&[0.5; 600], 100);
        let lost: Vec<bool> = frames(&mut ears).iter().map(|f| f.lost).collect();
        assert_eq!(lost, [true, true, false]);
    }

    #[test]
    fn it_knows_when_the_speakers_last_had_a_sound() {
        let mut ears = ears();
        ears.speakers(&[0.0; 160], 0);
        assert_eq!(ears.last_sound(), None);
        ears.mic(&[0.0; 1000], 0);
        ears.speakers(&[0.2; 160], 0);
        assert_eq!(ears.last_sound(), Some(1000));
        ears.mic(&[0.0; 1000], 0);
        ears.speakers(&[0.0005; 160], 0);
        assert_eq!(ears.last_sound(), Some(1000));
        assert_eq!(ears.sound_ms(), 10);
        // What didn't get here may have been a sound.
        ears.speakers(&[0.0; 160], 160);
        assert_eq!(ears.last_sound(), Some(2000));
    }

    #[test]
    fn a_frame_knows_what_was_playing_when_it_left_the_speakers() {
        struct Delay;
        impl Cancel for Delay {
            fn render(&mut self, _: &[f32]) {}
            fn capture(&mut self, frame: &[f32; echo::FRAME]) -> Cleaned {
                Cleaned::same(*frame)
            }
            fn delay_ms(&self) -> i64 {
                32
            }
        }
        let mut ears = Ears::new(RATE, RATE, Some(Box::new(Delay)), detectors());
        let mut played = vec![];
        for i in 0..100 {
            let level = if i == 40 { 0.5 } else { 0.0 };
            ears.speakers(&[level; FRAME], 0);
            ears.mic(&[0.0; FRAME], 0);
            played.extend(frames(&mut ears).iter().map(|f| f.played));
        }
        // Two frames later, spread over what the 10 ms frames hold back.
        let heard: f32 = played[42..=43].iter().sum();
        assert!((heard - 0.25).abs() < 1e-3, "{played:?}");
    }

    #[test]
    fn the_detector_forgets_what_it_did_not_hear() {
        let resets = std::rc::Rc::default();
        let detector = || Box::new(Loudness(std::rc::Rc::clone(&resets)));
        let mut ears = Ears::new(RATE, RATE, None, [detector(), detector(), detector()]);
        ears.mic(&[0.5; 3200], 0);
        assert!(ears.next(false).unwrap().voice.clean);
        assert!(!ears.next(true).unwrap().voice.clean);
        assert!(!ears.next(true).unwrap().voice.clean);
        assert_eq!(resets.get(), 0);
        assert!(ears.next(false).unwrap().voice.clean);
        assert!(ears.next(false).unwrap().voice.clean);
        // Each of the three, once.
        assert_eq!(resets.get(), 3);
    }
}
