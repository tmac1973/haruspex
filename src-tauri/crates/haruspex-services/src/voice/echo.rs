//! Takes what the speakers play out of what the microphone hears, so the
//! microphone can stay open while Haruspex talks.

use sonora::config::{
    EchoCanceller as CancelEcho, EchoCanceller3Config, NoiseSuppression, NoiseSuppressionLevel,
};
use sonora::{AudioProcessing, Config, StreamConfig};

/// The rate both sides are given at.
pub const RATE: u32 = 16_000;
/// Samples in a frame: 10 ms.
pub const FRAME: usize = 160;
/// How well the echo is being cancelled.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EchoStats {
    /// How much quieter the canceller makes the echo, in dB.
    pub erle_db: f32,
    /// How long after `render` a sound comes back in the microphone.
    pub delay_ms: i32,
    /// How closely the cleaned microphone still follows what was played, 0 to
    /// 1. It is slow: it takes about 10 s of audio to rise or fall.
    pub residual_likelihood: f32,
}

/// A microphone frame without the echo, three ways: no one setting keeps both
/// the echo out and a voice whole.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cleaned {
    /// To write down. A voice over the speech is nearly whole, and so is some
    /// of the echo.
    pub gentle: [f32; FRAME],
    /// Little of either is missing or left.
    pub clean: [f32; FRAME],
    /// To make sure that there is a voice. Next to no echo is left, but a voice
    /// over the speech has holes in it.
    pub strict: [f32; FRAME],
}

impl Cleaned {
    /// Sound that holds no echo.
    pub fn same(sound: [f32; FRAME]) -> Self {
        Self {
            gentle: sound,
            clean: sound,
            strict: sound,
        }
    }
}

/// WebRTC's echo canceller on 16 kHz mono. Give it everything the speakers
/// play, silence too, and every microphone frame; it finds the delay between
/// the two by itself.
pub struct EchoCanceller {
    gentle: AudioProcessing,
    clean: AudioProcessing,
    strict: AudioProcessing,
    /// Played samples waiting to fill a frame.
    played: Vec<f32>,
}

// The settings below were found with the room check's recordings of five
// microphones; see `plan/voice-conversation/phase-03-conversation-engine.md`.

fn gentle() -> EchoCanceller3Config {
    let mut config = EchoCanceller3Config::default();
    let normal = &mut config.suppressor.normal_tuning;
    // How loud an echo may be, next to the voice, before it is taken down, and
    // before it is taken out: about five times the defaults.
    (normal.mask_lf.enr_transparent, normal.mask_lf.enr_suppress) = (1.5, 2.0);
    (normal.mask_hf.enr_transparent, normal.mask_hf.enr_suppress) = (0.4, 0.5);
    comes_back(&mut config, 4.0);
    config
}

fn strict() -> EchoCanceller3Config {
    let mut config = EchoCanceller3Config::default();
    // How much of an echo is left after each 4 ms. The default, 0.83, expects
    // it to be gone within 300 ms, and lets through what rings for longer.
    config.ep_strength.default_len = 0.975;
    config.ep_strength.nearend_len = 0.975;
    comes_back(&mut config, 12.0);
    config
}

/// How much louder a sound may get every 4 ms, once it isn't taken for echo.
/// The default is 2.
fn comes_back(config: &mut EchoCanceller3Config, times: f32) {
    config.suppressor.normal_tuning.max_inc_factor = times;
    config.suppressor.nearend_tuning.max_inc_factor = times;
}

impl Default for EchoCanceller {
    fn default() -> Self {
        Self::new()
    }
}

impl EchoCanceller {
    pub fn new() -> Self {
        Self::build(true)
    }

    /// Hands the microphone back as it is, but still scores how much of it is
    /// echo. The room check compares a real canceller with this.
    pub fn measure_only() -> Self {
        Self::build(false)
    }

    fn build(cancels: bool) -> Self {
        let format = StreamConfig::new(RATE, 1);
        let build = |noise, config| {
            AudioProcessing::builder()
                .config(Config {
                    echo_canceller: cancels.then(CancelEcho::default),
                    // It also takes down what little echo gets through.
                    noise_suppression: cancels.then(|| NoiseSuppression {
                        level: noise,
                        ..Default::default()
                    }),
                    ..Default::default()
                })
                .echo_canceller3_config(config)
                .capture_config(format)
                .render_config(format)
                .echo_detector(true)
                .build()
        };
        Self {
            gentle: build(NoiseSuppressionLevel::Moderate, gentle()),
            clean: build(NoiseSuppressionLevel::Moderate, Default::default()),
            // The quieter the room gets, the more the rest of an echo stands
            // out as speech.
            strict: build(NoiseSuppressionLevel::Low, strict()),
            played: Vec::with_capacity(FRAME),
        }
    }

    /// Samples on their way to the speakers, in chunks of any size. Call it
    /// before the microphone can have heard them.
    pub fn render(&mut self, samples: &[f32]) {
        self.played.extend(samples.iter().copied().map(in_range));
        let mut unused = [0.0; FRAME];
        let (frames, rest) = self.played.as_chunks::<FRAME>();
        let whole = self.played.len() - rest.len();
        for frame in frames {
            for apm in [&mut self.gentle, &mut self.clean, &mut self.strict] {
                // The only errors are for formats, and this one is fixed.
                let done = apm.process_render_f32(&[frame], &mut [&mut unused]);
                debug_assert_eq!(done, Ok(()));
            }
        }
        self.played.drain(..whole);
    }

    /// One microphone frame in, the same frame without the echo out. The
    /// result stays within -1 to 1, which the voice detector insists on.
    pub fn capture(&mut self, frame: &[f32; FRAME]) -> Cleaned {
        let heard = frame.map(in_range);
        let through = |apm: &mut AudioProcessing| {
            let mut out = [0.0; FRAME];
            let done = apm.process_capture_f32(&[&heard], &mut [&mut out]);
            debug_assert_eq!(done, Ok(()));
            out.map(in_range)
        };
        Cleaned {
            gentle: through(&mut self.gentle),
            clean: through(&mut self.clean),
            strict: through(&mut self.strict),
        }
    }

    pub fn stats(&self) -> EchoStats {
        let s = self.clean.statistics();
        EchoStats {
            erle_db: s.echo_return_loss_enhancement.unwrap_or_default() as f32,
            delay_ms: s.delay_ms.unwrap_or_default(),
            residual_likelihood: s.residual_echo_likelihood.unwrap_or_default() as f32,
        }
    }
}

/// The filters remember what they are given, so one bad sample from a driver
/// would spoil every frame after it.
pub(super) fn in_range(sample: f32) -> f32 {
    if sample.is_finite() {
        sample.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice::segmenter::{self, VOICE_THRESHOLD};
    use crate::voice::test_room::{samples, speech, through_room, Room, CLIPS, SECOND};
    use crate::voice::Detector;

    /// What is left: gentle, clean and strict.
    fn cancel(canceller: &mut EchoCanceller, played: &[f32], heard: &[f32]) -> [Vec<f32>; 3] {
        let mut left = [vec![], vec![], vec![]];
        let frames = |side| <[f32]>::as_chunks::<FRAME>(side).0.iter();
        for (p, h) in frames(played).zip(frames(heard)) {
            canceller.render(p);
            let c = canceller.capture(h);
            for (left, new) in left.iter_mut().zip([c.gentle, c.clean, c.strict]) {
                left.extend(new);
            }
        }
        left
    }

    fn energy(samples: &[f32]) -> f32 {
        samples.iter().map(|s| s * s).sum()
    }

    fn voiced(samples: &[f32]) -> Vec<bool> {
        let mut detector = Detector::default_boxed();
        let frames = samples.as_chunks::<{ segmenter::FRAME }>().0;
        frames
            .iter()
            .map(|f| detector.predict_f32(f) >= VOICE_THRESHOLD)
            .collect()
    }

    /// Nine seconds of its own voice, then three with a person talking over
    /// it, 6 dB louder at the microphone, as at a desk.
    fn only_the_person_is_left(delay_ms: usize) {
        const TALKS_FROM: usize = 9 * SECOND;
        let played = speech(12, 110.0, 1);
        let mut heard = through_room(&played, delay_ms);
        let mut person = speech(3, 190.0, 2);
        let gain = (4.0 * energy(&heard[TALKS_FROM..]) / energy(&person)).sqrt();
        for (h, p) in heard[TALKS_FROM..].iter_mut().zip(&mut person) {
            *p *= gain;
            *h += *p;
        }
        let mut canceller = EchoCanceller::new();
        let [_, clean, strict] = cancel(&mut canceller, &played, &heard);

        for clean in [&clean, &strict] {
            let alone = 3 * SECOND..TALKS_FROM;
            let drop = 10.0 * (energy(&heard[alone.clone()]) / energy(&clean[alone])).log10();
            assert!(drop >= 30.0, "echo only {drop:.1} dB down");
        }
        // The canceller ducks the bands both voices share, so about half is
        // as good as it gets, however loud the person is.
        let kept = energy(&clean[TALKS_FROM..]) / energy(&person);
        assert!(kept >= 0.4, "only {kept:.2} of the person kept");

        // The room check's pass marks.
        let voiced = voiced(&strict);
        let (alone, talking) = voiced.split_at(TALKS_FROM / segmenter::FRAME);
        let longest = alone[3 * SECOND / segmenter::FRAME..].split(|v| !v);
        assert!(longest.map(<[bool]>::len).max() < Some(8));
        let share = talking.iter().filter(|v| **v).count() as f32 / talking.len() as f32;
        assert!(share >= 0.35, "only {share:.2} of the person voiced");

        let delay = canceller.stats().delay_ms;
        assert!(delay.abs_diff(delay_ms as i32) <= 20, "found {delay} ms");
    }

    #[test]
    fn only_the_person_is_left_after_40_ms() {
        only_the_person_is_left(40);
    }

    #[test]
    fn only_the_person_is_left_after_120_ms() {
        only_the_person_is_left(120);
    }

    #[test]
    fn only_the_person_is_left_after_250_ms() {
        only_the_person_is_left(250);
    }

    /// The clips one after another, with no quiet between them.
    fn talk() -> Vec<f32> {
        let clips = CLIPS.iter().map(|(_, wav, _)| samples(wav));
        clips
            .flat_map(|c| c[..c.len() - SECOND / 5].to_vec())
            .collect()
    }

    #[test]
    fn a_room_that_rings_does_not_talk_back_after_a_quiet_second() {
        let played = [vec![0.0; SECOND], talk(), talk()].concat();
        let heard = Room::ringing(80, 300).hear(&played, 0..played.len());
        let [_, clean, strict] = cancel(&mut EchoCanceller::new(), &played, &heard);
        let voiced = |left: &[f32]| voiced(left).iter().filter(|v| **v).count();
        assert_eq!(voiced(&strict), 0);
        // Otherwise the strict one isn't needed.
        assert!(voiced(&clean) > 0);
    }

    #[test]
    fn a_bad_sample_does_not_spoil_what_follows() {
        let mut canceller = EchoCanceller::new();
        canceller.render(&[f32::NAN; FRAME]);
        canceller.capture(&[f32::INFINITY; FRAME]);
        let played = speech(1, 110.0, 1);
        let clean = cancel(&mut canceller, &played, &through_room(&played, 40));
        assert!(clean.iter().flatten().all(|s| s.is_finite()));
        assert!(canceller.stats().residual_likelihood.is_finite());
    }

    #[test]
    fn measuring_only_leaves_the_microphone_alone() {
        let played = speech(6, 110.0, 1);
        let heard = through_room(&played, 40);
        let mut off = EchoCanceller::measure_only();
        for same in cancel(&mut off, &played, &heard) {
            for (a, b) in same.iter().zip(&heard) {
                assert!((a - b).abs() < 1e-4, "{a} vs {b}");
            }
        }
        let mut on = EchoCanceller::new();
        cancel(&mut on, &played, &heard);
        let (off, on) = (off.stats(), on.stats());
        assert!(
            off.residual_likelihood > 2.0 * on.residual_likelihood,
            "{off:?} vs {on:?}"
        );
    }
}
