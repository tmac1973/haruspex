//! Tells Haruspex's own voice from the user's, and says when to stop trying.
//!
//! Words can't tell: the speech models write leaked echo down as "Okay." or
//! "Thank you.", hardly ever as what was playing. Three facts can. An echo ends
//! when the speech does, and the conversation pauses its speech as soon as a
//! voice opens. The canceller takes most of an echo away, but little of a
//! person. And what it lets through is quieter than the user, or sounds like
//! what was played. The numbers were chosen on recordings of real rooms; see
//! `plan/voice-conversation/phase-03-conversation-engine.md`, step 9.

use super::echo::RATE;
use super::listener::LEAST_VOICED;
use super::segmenter::FRAME;
use std::collections::VecDeque;

/// Samples in a millisecond, on the microphone's clock.
pub const MS: i64 = RATE as i64 / 1000;

/// An utterance is judged when it opened over speech, or this soon after it.
const JUDGED_AFTER: i64 = 300 * MS;
/// An echo may go on this long after the last of the speech reached the
/// microphone.
const FADING: i64 = 50 * MS;
/// 4 dB, as a ratio of powers.
const FOUR_DB: f32 = 2.512;
/// 6 dB, as a ratio of powers.
const SIX_DB: f32 = 3.981;
/// 10 dB, as a ratio of powers.
const TEN_DB: f32 = 10.0;
/// An echo that got past a canceller is at least this much quieter than the
/// user, in dB.
const QUIETER: f32 = 12.0;
/// One that also sounds like what was played needs to be only this much quieter,
/// in dB.
const SOFTER: f32 = 5.0;
/// An utterance sounds like what was played from this score on; see
/// [`Ears::alike`](super::ears::Ears::alike). On headphones 86% of recorded echoes
/// get it, and 0.4% of a person's phrases: over 8, 2.2% do.
const ALIKE: f32 = 9.0;
/// And so much like it that it can be as loud as the user. None of 71 phrases
/// that were as loud got it.
const SURELY_ALIKE: f32 = 15.0;
/// How many utterances the user's usual voice is the median of.
const USUAL: usize = 5;
/// Frames of speech the canceller is judged by (5 s).
const PROVEN_OVER: usize = 312;
/// How many of them have to be good.
const PROVEN_BY: usize = 30;
/// In how many percent of them nothing at all may be heard of the speech before
/// there is no echo. With the weakest echo on record, 75 is too few.
const NO_ECHO: usize = 85;
/// Frames of speech after a break in the sound that prove nothing (0.5 s). The
/// canceller seems to work until the echo that it no longer expects comes.
const SETTLING: usize = 31;
/// Speech quieter than this proves nothing about the canceller (-45 dBFS).
const LOUD_ENOUGH: f32 = 3.16e-5;
/// Nobody hears a sound this quiet, whatever the room (-80 dBFS).
const INAUDIBLE: f32 = 1e-8;
/// Samples in a stretch of the quiet room (200 ms).
const STRETCH: usize = 200 * MS as usize;
/// Stretches it is the quietest of (60 s).
const STRETCHES: usize = 300;

/// Who takes the echo out of the microphone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EchoMode {
    /// The conversation itself, from what the speakers were given.
    Here,
    /// Whoever sends the audio has done it, as a browser does.
    Upstream,
}

/// The mean square of some samples.
pub fn power(samples: &[f32]) -> f32 {
    samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32
}

/// Until when speech can be heard in the room, in samples on the
/// microphone's clock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Audible {
    /// Speech is playing, so there is no end yet.
    pub going_on: bool,
    /// When the last of it reached the microphone, or will. `None` before the
    /// first.
    pub until: Option<i64>,
    /// How much later than that an echo may still come. 0 when the delay from
    /// the speakers to the microphone is known.
    pub unsure: i64,
}

impl Audible {
    /// Whether speech could be heard at `at`, which must not be before the
    /// last speech began.
    pub fn at(&self, at: i64) -> bool {
        self.going_on || self.until.is_some_and(|until| at < until)
    }

    /// How long the room had been without speech at `at`: since the start of
    /// the conversation when there was none.
    pub fn quiet_ms(&self, at: i64) -> u32 {
        if self.at(at) {
            return 0;
        }
        let quiet = at - self.until.unwrap_or_default();
        u32::try_from(quiet / MS).unwrap_or_default()
    }

    /// Whether an utterance that opened at `opened` can be an echo.
    pub fn can_be_echo(&self, opened: i64) -> bool {
        let judged = |until| opened <= until + self.unsure + JUDGED_AFTER;
        self.going_on || self.until.is_some_and(judged)
    }

    /// From when on nothing the microphone hears is an echo.
    fn stop(&self) -> Option<i64> {
        let until = self.until.filter(|_| !self.going_on);
        until.map(|until| until + self.unsure + FADING)
    }

    /// How many of these frames came when no echo was left.
    pub fn after(&self, voiced: &[Voiced]) -> usize {
        let stop = self.stop().unwrap_or(i64::MAX);
        voiced.iter().filter(|v| v.at >= stop).count()
    }
}

/// A frame that held a voice.
#[derive(Clone, Copy, Debug)]
pub struct Voiced {
    /// Its first sample.
    pub at: i64,
    /// Its power in the microphone.
    pub mic: f32,
    /// Its power once the echo was taken out.
    pub clean: f32,
    /// Whether the strict canceller left a voice in it too.
    pub sure: bool,
}

/// What the microphone heard of a frame of speech.
#[derive(Clone, Copy, PartialEq)]
enum Speech {
    /// Nothing at all.
    Nothing,
    /// So little that it may have been the room.
    Gone,
    /// An echo that the canceller took out.
    TakenOut,
    /// An echo, or a person.
    Left,
}

pub struct SelfEcho {
    mode: EchoMode,
    room: QuietRoom,
    /// What became of each of the last frames of speech.
    speech: VecDeque<Speech>,
    /// How many frames of speech don't count yet.
    settling: usize,
    /// How loud the user's last utterances were, in dB.
    usual: VecDeque<f32>,
}

impl SelfEcho {
    pub fn new(mode: EchoMode) -> Self {
        Self {
            mode,
            room: QuietRoom::default(),
            speech: VecDeque::with_capacity(PROVEN_OVER + 1),
            settling: 0,
            usual: VecDeque::with_capacity(USUAL + 1),
        }
    }

    /// Learns from a frame how quiet the room is and, when nobody was
    /// speaking, how well the canceller works. `played` is the power of what
    /// was playing when the sound in this frame left the speakers.
    pub fn learn(&mut self, mic: &[f32; FRAME], clean: f32, played: f32, nobody_speaks: bool) {
        if self.mode == EchoMode::Upstream {
            return;
        }
        let quiet = self.room.quietest;
        self.room.hear(mic);
        if !nobody_speaks || played <= LOUD_ENOUGH {
            return;
        }
        if self.settling > 0 {
            self.settling -= 1;
            return;
        }
        let mic = power(mic);
        self.speech.push_back(match quiet {
            Some(quiet) if mic <= INAUDIBLE.max(quiet * FOUR_DB) => Speech::Nothing,
            Some(quiet) if mic <= quiet * TEN_DB => Speech::Gone,
            _ if clean * SIX_DB <= mic => Speech::TakenOut,
            _ => Speech::Left,
        });
        if self.speech.len() > PROVEN_OVER {
            self.speech.pop_front();
        }
    }

    /// The sound broke off, so the canceller compares the microphone with the
    /// wrong moment, or an echo began that it doesn't know. It has to show again
    /// that it works.
    pub fn doubt(&mut self) {
        self.speech.clear();
        self.settling = SETTLING;
    }

    /// Whether the canceller has shown that it works, or that there is no
    /// echo to cancel.
    pub fn proven(&self) -> bool {
        let left = self.speech.iter().filter(|s| **s == Speech::Left).count();
        let good = self.speech.len() - left;
        good >= PROVEN_BY && good >= 2 * left
    }

    /// Whether nothing of the speech comes back, as on headphones. Then the
    /// microphone is best heard as it is: a canceller waits for an echo, and
    /// takes a person for it.
    pub fn no_echo(&self) -> bool {
        let nothing = self.speech.iter().filter(|s| **s == Speech::Nothing);
        let nothing = nothing.count();
        nothing >= PROVEN_BY && 100 * nothing >= NO_ECHO * self.speech.len()
    }

    /// Learns how loud the user is from an utterance that was surely theirs.
    pub fn learn_voice(&mut self, voiced: &[Voiced]) {
        self.usual.push_back(level(voiced));
        if self.usual.len() > USUAL {
            self.usual.pop_front();
        }
    }

    fn usual_voice(&self) -> Option<f32> {
        let mut levels: Vec<f32> = self.usual.iter().copied().collect();
        levels.sort_by(f32::total_cmp);
        levels.get(levels.len() / 2).copied()
    }

    /// From which score on an utterance is what was played, though the canceller
    /// let it through. It does so with the first echo, and when somebody moves.
    /// `None` when there is no canceller here.
    pub fn alike(&self, voiced: &[Voiced]) -> Option<f32> {
        let soft = || self.quieter(voiced).is_some_and(|q| q >= SOFTER);
        let alike = if self.no_echo() || soft() {
            ALIKE
        } else {
            SURELY_ALIKE
        };
        (self.mode == EchoMode::Here).then_some(alike)
    }

    /// How much quieter than the user's usual voice an utterance is, in dB.
    /// `None` until they have said something with nothing playing.
    fn quieter(&self, voiced: &[Voiced]) -> Option<f32> {
        self.usual_voice().map(|usual| usual - level(voiced))
    }

    /// Whether an utterance that can be an echo is one, when it sounds like what
    /// was played with this score.
    pub fn is_own(&self, voiced: &[Voiced], audible: &Audible, alike: f32) -> bool {
        let after = audible.after(voiced);
        if after >= LEAST_VOICED || after == voiced.len() || self.no_echo() {
            return false;
        }
        match self.mode {
            EchoMode::Here => {
                let stop = audible.stop().unwrap_or(i64::MAX);
                let before = voiced.iter().filter(|v| v.at < stop);
                let (mic, clean) =
                    before.fold((0.0, 0.0), |(mic, clean), v| (mic + v.mic, clean + v.clean));
                let quieter = self.quieter(voiced);
                let past = quieter.is_some_and(|q| q >= QUIETER);
                let like_the_user = alike < ALIKE && quieter.is_some_and(|q| q < SOFTER);
                clean * SIX_DB <= mic || past || !self.proven() && !like_the_user
            }
            EchoMode::Upstream => self.quieter(voiced).is_none_or(|q| q >= QUIETER),
        }
    }
}

/// How loud some frames were, in dB.
fn level(voiced: &[Voiced]) -> f32 {
    let sum: f32 = voiced.iter().map(|v| v.clean).sum();
    10.0 * (sum / voiced.len().max(1) as f32 + 1e-12).log10()
}

/// Finds how loud the room is when nothing happens in it.
#[derive(Default)]
struct QuietRoom {
    energy: f32,
    samples: usize,
    /// The power of each of the last stretches; `None` for digital silence,
    /// which says nothing about the room.
    stretches: VecDeque<Option<f32>>,
    quietest: Option<f32>,
}

impl QuietRoom {
    fn hear(&mut self, mic: &[f32]) {
        for sample in mic {
            self.energy += sample * sample;
            self.samples += 1;
            if self.samples < STRETCH {
                continue;
            }
            let power = self.energy / STRETCH as f32;
            (self.energy, self.samples) = (0.0, 0);
            self.stretches.push_back(Some(power).filter(|p| *p > 0.0));
            if self.stretches.len() > STRETCHES {
                self.stretches.pop_front();
            }
            let heard = self.stretches.iter().flatten().copied();
            self.quietest = heard.min_by(f32::total_cmp);
        }
    }
}

/// Counts how often a voice opened over speech and ended with it, and says
/// when that is too often to go on listening while speaking. The clock it is
/// given runs only while speech can be heard, in frames.
#[derive(Default)]
pub struct Strikes {
    own: VecDeque<u64>,
    judged: VecDeque<u64>,
    any: VecDeque<u64>,
}

/// Seconds of speech, in frames.
const fn seconds(seconds: u64) -> u64 {
    seconds * RATE as u64 / FRAME as u64
}

impl Strikes {
    /// Notes an utterance that opened over speech at `clock` and had fewer
    /// than 10 voiced frames after it. `judged` when it was long enough to be
    /// speech, and `own` when it was taken for Haruspex's voice. Returns true
    /// when it is time to take turns.
    pub fn note(&mut self, clock: u64, judged: bool, own: bool) -> bool {
        let mut too_often = strike(&mut self.any, clock, 5, seconds(10));
        if judged {
            too_often |= strike(&mut self.judged, clock, 3, seconds(10));
        }
        if own {
            too_often |= strike(&mut self.own, clock, 3, seconds(60));
        }
        too_often
    }
}

/// Whether this is the `most`th strike within `within`.
fn strike(strikes: &mut VecDeque<u64>, clock: u64, most: usize, within: u64) -> bool {
    strikes.push_back(clock);
    if strikes.len() > most {
        strikes.pop_front();
    }
    strikes.len() == most && clock.saturating_sub(strikes[0]) <= within
}

#[cfg(test)]
mod tests {
    use super::*;

    const F: i64 = FRAME as i64;
    /// The score of an utterance that has nothing in common with the speech.
    const UNLIKE: f32 = 5.0;

    /// Speech that stopped being audible at frame `end`.
    fn ended_at(end: i64) -> Audible {
        Audible {
            going_on: false,
            until: Some(end * F),
            unsure: 0,
        }
    }

    /// Voiced frames, `taken_db` quieter once the echo was taken out.
    fn voice(frames: std::ops::Range<i64>, mic_db: f32, taken_db: f32) -> Vec<Voiced> {
        let from_db = |db: f32| 10f32.powf(db / 10.0);
        let frame = |i| Voiced {
            at: i * F,
            mic: from_db(mic_db),
            clean: from_db(mic_db - taken_db),
            sure: true,
        };
        frames.map(frame).collect()
    }

    fn noise(level: f32, i: usize) -> [f32; FRAME] {
        std::array::from_fn(|n| {
            if (n + i).is_multiple_of(2) {
                level
            } else {
                -level
            }
        })
    }

    /// After a second of quiet, `frames` of speech that comes back at `mic`,
    /// of which the canceller leaves `clean`.
    fn after_speech(frames: usize, mic: f32, clean: f32) -> SelfEcho {
        let mut echo = SelfEcho::new(EchoMode::Here);
        for i in 0..63 {
            echo.learn(&noise(0.001, i), 1e-6, 0.0, true);
        }
        hear_speech(&mut echo, frames, mic, clean);
        echo
    }

    fn hear_speech(echo: &mut SelfEcho, frames: usize, mic: f32, clean: f32) {
        for i in 0..frames {
            echo.learn(&noise(mic, i), clean * clean, 0.01, true);
        }
    }

    #[test]
    fn a_canceller_that_works_proves_itself_in_half_a_second() {
        assert!(!after_speech(29, 0.1, 0.01).proven());
        assert!(after_speech(30, 0.1, 0.01).proven());
    }

    #[test]
    fn so_does_a_room_with_no_echo() {
        assert!(after_speech(30, 0.002, 0.002).proven());
    }

    #[test]
    fn there_is_no_echo_when_nothing_at_all_is_heard() {
        let word = voice(0..15, -30.0, 10.0);
        assert!(!after_speech(29, 0.0012, 0.0012).no_echo());
        let mut echo = after_speech(30, 0.0012, 0.0012);
        assert!(echo.no_echo());
        // Then nothing can be its own.
        assert!(!echo.is_own(&word, &ended_at(20), UNLIKE));
        // The sixth frame with something in it is too much.
        hear_speech(&mut echo, 5, 0.1, 0.1);
        assert!(echo.no_echo());
        hear_speech(&mut echo, 1, 0.1, 0.1);
        assert!(!echo.no_echo());
        // Nor does a faint echo count as none.
        let faint = after_speech(300, 0.002, 0.001);
        assert!(faint.proven() && !faint.no_echo());
        assert!(faint.is_own(&word, &ended_at(20), UNLIKE));
    }

    #[test]
    fn one_that_does_nothing_never_does() {
        assert!(!after_speech(3000, 0.1, 0.1).proven());
        // One that takes 5 dB off isn't good enough either.
        assert!(!after_speech(3000, 0.1, 0.0562).proven());
    }

    #[test]
    fn one_that_stops_working_is_found_out() {
        let mut echo = after_speech(3000, 0.1, 0.01);
        hear_speech(&mut echo, 104, 0.1, 0.1);
        assert!(echo.proven());
        hear_speech(&mut echo, 1, 0.1, 0.1);
        assert!(!echo.proven());
    }

    #[test]
    fn after_a_break_in_the_sound_it_has_to_prove_itself_again() {
        let mut echo = after_speech(3000, 0.1, 0.01);
        echo.doubt();
        hear_speech(&mut echo, SETTLING + 29, 0.1, 0.01);
        assert!(!echo.proven());
        hear_speech(&mut echo, 1, 0.1, 0.01);
        assert!(echo.proven());
    }

    #[test]
    fn quiet_speech_and_a_speaking_user_prove_nothing() {
        let mut echo = after_speech(0, 0.0, 0.0);
        for i in 0..100 {
            echo.learn(&noise(0.1, i), 1e-6, 3e-5, true);
            echo.learn(&noise(0.1, i), 1e-6, 0.01, false);
        }
        assert!(!echo.proven());
    }

    #[test]
    fn digital_silence_is_not_the_quiet_of_the_room() {
        let mut room = QuietRoom::default();
        room.hear(&[0.0; STRETCH]);
        assert_eq!(room.quietest, None);
        room.hear(&[0.1; STRETCH]);
        room.hear(&[0.01; STRETCH]);
        room.hear(&[0.0; STRETCH]);
        let near = |q: Option<f32>, want: f32| q.is_some_and(|q| (q / want - 1.0).abs() < 0.01);
        assert!(near(room.quietest, 1e-4));
        // It is forgotten after a minute.
        for _ in 0..STRETCHES - 1 {
            room.hear(&[0.1; STRETCH]);
        }
        assert!(near(room.quietest, 1e-2));
    }

    #[test]
    fn an_echo_ends_with_the_speech_and_mostly_goes() {
        let echo = after_speech(100, 0.1, 0.01);
        let stopped = ended_at(20);
        // 50 ms are a little over 3 frames, so these all came before the stop.
        assert!(echo.is_own(&voice(0..24, -30.0, 6.1), &stopped, UNLIKE));
        assert!(!echo.is_own(&voice(0..24, -30.0, 5.9), &stopped, UNLIKE));
        // Up to 9 frames may come after it.
        assert!(echo.is_own(&voice(0..33, -30.0, 10.0), &stopped, UNLIKE));
        assert!(!echo.is_own(&voice(0..34, -30.0, 10.0), &stopped, UNLIKE));
        // None before it.
        assert!(!echo.is_own(&voice(24..34, -30.0, 10.0), &stopped, UNLIKE));
    }

    #[test]
    fn one_that_gets_past_the_canceller_is_quieter_than_the_user() {
        let mut echo = after_speech(100, 0.1, 0.01);
        let (stopped, word) = (ended_at(20), |db| voice(0..15, db, 2.0));
        // Nobody has spoken, so nothing is quieter than usual.
        assert!(!echo.is_own(&word(-60.0), &stopped, UNLIKE));
        assert_eq!(echo.alike(&word(-60.0)), Some(SURELY_ALIKE));
        echo.learn_voice(&voice(0..50, -30.0, 0.0));
        assert!(echo.is_own(&word(-40.1), &stopped, UNLIKE));
        assert!(!echo.is_own(&word(-39.9), &stopped, UNLIKE));
        // It is still a person who goes on after the speech.
        assert!(!echo.is_own(&voice(0..34, -40.1, 2.0), &stopped, UNLIKE));
        // One that also sounds like the speech may be louder.
        assert_eq!(echo.alike(&word(-33.1)), Some(ALIKE));
        assert_eq!(echo.alike(&word(-32.9)), Some(SURELY_ALIKE));
    }

    #[test]
    fn with_no_echo_a_quiet_voice_is_a_person() {
        let mut echo = after_speech(100, 0.0012, 0.0012);
        echo.learn_voice(&voice(0..50, -30.0, 0.0));
        assert!(!echo.is_own(&voice(0..15, -60.0, 0.0), &ended_at(20), UNLIKE));
        // Unless it is what was played: then an echo has begun.
        assert_eq!(echo.alike(&voice(0..15, -10.0, 0.0)), Some(ALIKE));
    }

    #[test]
    fn only_what_came_before_the_stop_is_compared() {
        let echo = after_speech(100, 0.1, 0.01);
        let mut voiced = voice(0..15, -30.0, 10.0);
        voiced.extend(voice(24..33, -10.0, 0.0));
        assert!(echo.is_own(&voiced, &ended_at(20), UNLIKE));
    }

    #[test]
    fn everything_is_own_until_the_canceller_has_proved_itself() {
        let echo = after_speech(20, 0.1, 0.01);
        assert!(echo.is_own(&voice(0..15, -30.0, 0.0), &ended_at(20), UNLIKE));
        assert!(!echo.is_own(&voice(0..34, -30.0, 0.0), &ended_at(20), UNLIKE));
    }

    #[test]
    fn but_a_user_as_loud_as_usual_is_heard_before_that() {
        let mut echo = after_speech(20, 0.1, 0.01);
        let (stopped, word) = (ended_at(20), |db| voice(0..15, db, 0.0));
        echo.learn_voice(&voice(0..50, -30.0, 0.0));
        assert!(!echo.is_own(&word(-34.9), &stopped, UNLIKE));
        assert!(echo.is_own(&word(-35.1), &stopped, UNLIKE));
        // Not when it sounds like the speech, or the canceller took it away.
        assert!(echo.is_own(&word(-30.0), &stopped, ALIKE));
        assert!(echo.is_own(&voice(0..15, -20.0, 6.1), &stopped, UNLIKE));
    }

    #[test]
    fn speech_that_goes_on_has_no_stop_yet() {
        let echo = after_speech(100, 0.1, 0.01);
        let going_on = Audible {
            going_on: true,
            until: Some(0),
            unsure: 0,
        };
        assert!(echo.is_own(&voice(0..200, -30.0, 10.0), &going_on, UNLIKE));
        assert_eq!(going_on.quiet_ms(500 * F), 0);
    }

    #[test]
    fn a_browser_goes_by_how_loud_the_user_is() {
        let mut echo = SelfEcho::new(EchoMode::Upstream);
        let stopped = ended_at(20);
        assert!(echo.is_own(&voice(0..15, -10.0, 0.0), &stopped, UNLIKE));
        assert!(!echo.is_own(&voice(0..34, -10.0, 0.0), &stopped, UNLIKE));
        for db in [-90.0, -10.0, -28.0, -30.0, -32.0, -34.0] {
            echo.learn_voice(&voice(0..50, db, 0.0));
        }
        // The first is forgotten, so the median is -30.
        assert!(echo.is_own(&voice(0..15, -42.1, 0.0), &stopped, UNLIKE));
        assert!(!echo.is_own(&voice(0..15, -41.9, 0.0), &stopped, UNLIKE));
        // It has no canceller here for an echo to get past.
        assert_eq!(echo.alike(&voice(0..15, -60.0, 0.0)), None);
    }

    #[test]
    fn with_no_known_delay_the_stop_is_later() {
        let unsure = Audible {
            unsure: 400 * MS,
            ..ended_at(20)
        };
        // 28 frames of an echo that came late are no person.
        let late = voice(0..48, -30.0, 0.0);
        assert!(ended_at(20).after(&late) >= LEAST_VOICED);
        assert!(unsure.after(&late) < LEAST_VOICED);
        assert!(unsure.can_be_echo(60 * F) && !ended_at(20).can_be_echo(60 * F));
        assert_eq!(unsure.quiet_ms(30 * F), 160);
    }

    #[test]
    fn only_what_opens_near_speech_can_be_an_echo() {
        let never = Audible {
            going_on: false,
            until: None,
            unsure: 0,
        };
        assert!(!never.can_be_echo(10));
        assert_eq!(never.quiet_ms(1600), 100);
        let ended = ended_at(100);
        assert!(ended.at(100 * F - 1));
        assert!(!ended.at(100 * F));
        assert!(ended.can_be_echo(100 * F + JUDGED_AFTER));
        assert!(!ended.can_be_echo(100 * F + JUDGED_AFTER + 1));
        assert_eq!(ended.quiet_ms(125 * F), 400);
    }

    #[test]
    fn strikes_count_by_kind_and_age() {
        // Seconds of speech at which each strike comes; which one is too many.
        let too_many = |times: &[u64], judged, own| {
            let mut strikes = Strikes::default();
            times
                .iter()
                .position(|t| strikes.note(seconds(*t), judged, own))
        };
        assert_eq!(too_many(&[0, 30, 60], true, true), Some(2));
        assert_eq!(too_many(&[0, 30, 61, 91, 122], true, true), None);
        assert_eq!(too_many(&[0, 30, 61, 80], true, true), Some(3));
        assert_eq!(too_many(&[0, 5, 10], true, false), Some(2));
        assert_eq!(too_many(&[0, 6, 12, 18, 24], true, false), None);
        assert_eq!(too_many(&[0, 2, 4, 6, 10], false, false), Some(4));
        assert_eq!(too_many(&[0, 3, 6, 9, 12, 15], false, false), None);
    }
}
