//! Takes what the speakers play out of what the microphone hears, so the
//! microphone can stay open while Haruspex talks.

use sonora::config::{EchoCanceller as CancelEcho, NoiseSuppression, NoiseSuppressionLevel};
use sonora::{AudioProcessing, Config, StreamConfig};

/// The rate both sides are given at.
pub const RATE: u32 = 16_000;
/// Samples in a frame: 10 ms.
pub const FRAME: usize = 160;
/// A `residual_likelihood` at or above this means the cleaned microphone
/// still holds echo. A lower one doesn't rule echo out.
// There is no clean line to draw. In the room check an uncancelled echo scored
// 0.14 to 0.59 (medians), a person talking 0.14 to 0.15, and nothing passed
// 0.28 with the canceller on, not even where a little echo leaked through.
pub const ECHO_LIKELY: f32 = 0.5;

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

/// WebRTC's echo canceller on 16 kHz mono. Give it everything the speakers
/// play, silence too, and every microphone frame; it finds the delay between
/// the two by itself.
pub struct EchoCanceller {
    apm: AudioProcessing,
    /// Played samples waiting to fill a frame.
    played: Vec<f32>,
}

impl Default for EchoCanceller {
    fn default() -> Self {
        Self::new()
    }
}

impl EchoCanceller {
    pub fn new() -> Self {
        Self::with_config(Config {
            echo_canceller: Some(CancelEcho::default()),
            // It also takes down what little echo gets through.
            noise_suppression: Some(NoiseSuppression {
                level: NoiseSuppressionLevel::Moderate,
                ..Default::default()
            }),
            ..Default::default()
        })
    }

    /// Hands the microphone back as it is, but still scores how much of it is
    /// echo. The room check compares a real canceller with this.
    pub fn measure_only() -> Self {
        Self::with_config(Config::default())
    }

    fn with_config(config: Config) -> Self {
        let format = StreamConfig::new(RATE, 1);
        Self {
            apm: AudioProcessing::builder()
                .config(config)
                .capture_config(format)
                .render_config(format)
                .echo_detector(true)
                .build(),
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
            // The only errors are for formats, and this one is fixed.
            let done = self.apm.process_render_f32(&[frame], &mut [&mut unused]);
            debug_assert_eq!(done, Ok(()));
        }
        self.played.drain(..whole);
    }

    /// One microphone frame in, the same frame without the echo out. The
    /// result stays within -1 to 1, which the voice detector insists on.
    pub fn capture(&mut self, frame: &[f32; FRAME]) -> [f32; FRAME] {
        let heard = frame.map(in_range);
        let mut clean = [0.0; FRAME];
        let done = self.apm.process_capture_f32(&[&heard], &mut [&mut clean]);
        debug_assert_eq!(done, Ok(()));
        clean.map(in_range)
    }

    pub fn stats(&self) -> EchoStats {
        let s = self.apm.statistics();
        EchoStats {
            erle_db: s.echo_return_loss_enhancement.unwrap_or_default() as f32,
            delay_ms: s.delay_ms.unwrap_or_default(),
            residual_likelihood: s.residual_echo_likelihood.unwrap_or_default() as f32,
        }
    }
}

/// The filters remember what they are given, so one bad sample from a driver
/// would spoil every frame after it.
fn in_range(sample: f32) -> f32 {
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
    use crate::voice::Detector;

    const SECOND: usize = RATE as usize;

    /// A small seeded generator, so every run hears the same room.
    struct Noise(u32);

    impl Noise {
        /// Evenly spread between -1 and 1.
        fn next(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0
        }
    }

    /// Something shaped like speech: syllables of a wavering, breathy voice
    /// and its harmonics, or of hiss, with a pause now and then.
    fn speech(seconds: usize, pitch: f32, seed: u32) -> Vec<f32> {
        let mut noise = Noise(seed);
        let mut out = Vec::with_capacity(seconds * SECOND);
        let mut turn = 0.0f32;
        while out.len() < seconds * SECOND {
            let length = (SECOND as f32 * (0.16 + 0.08 * noise.next())) as usize;
            let kind = noise.next();
            let hz = pitch * (1.0 + 0.25 * noise.next());
            let bright = 0.8 + 0.08 * noise.next();
            for i in 0..length {
                let envelope = (std::f32::consts::PI * i as f32 / length as f32).sin();
                turn = (turn + hz / RATE as f32).fract();
                let sound = if kind > 0.8 {
                    0.0
                } else if kind > 0.5 {
                    0.3 * noise.next()
                } else {
                    let voice: f32 = (1..=24)
                        .map(|h| {
                            let angle = std::f32::consts::TAU * turn * h as f32;
                            angle.sin() * bright.powi(h)
                        })
                        .sum();
                    0.2 * voice + 0.05 * noise.next()
                };
                out.push(sound * envelope);
            }
        }
        out.truncate(seconds * SECOND);
        out
    }

    /// What a microphone hears of `played`: the direct sound after
    /// `delay_ms`, then 150 ms of fading reflections.
    fn through_room(played: &[f32], delay_ms: usize) -> Vec<f32> {
        let mut noise = Noise(77);
        let delay = delay_ms * SECOND / 1000;
        let tail = 150 * SECOND / 1000;
        let mut paths = vec![(delay, 0.5f32)];
        // One reflection in every 8 samples is dense enough to sound like a
        // room, and keeps the test quick without optimisation.
        for start in (1..tail).step_by(8) {
            let at = start + ((noise.next() + 1.0) * 3.9) as usize;
            let fade = (-6.0 * at as f32 / tail as f32).exp();
            paths.push((delay + at, 0.12 * noise.next() * fade));
        }
        let mut heard: Vec<f32> = played.iter().map(|_| 0.0005 * noise.next()).collect();
        for (at, gain) in paths {
            for (h, p) in heard.iter_mut().skip(at).zip(played) {
                *h += p * gain;
            }
        }
        heard
    }

    fn cancel(canceller: &mut EchoCanceller, played: &[f32], heard: &[f32]) -> Vec<f32> {
        let mut clean = Vec::with_capacity(heard.len());
        let frames = |side| <[f32]>::as_chunks::<FRAME>(side).0.iter();
        for (p, h) in frames(played).zip(frames(heard)) {
            canceller.render(p);
            clean.extend(canceller.capture(h));
        }
        clean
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
        let clean = cancel(&mut canceller, &played, &heard);

        let alone = 3 * SECOND..TALKS_FROM;
        let drop = 10.0 * (energy(&heard[alone.clone()]) / energy(&clean[alone])).log10();
        assert!(drop >= 30.0, "echo only {drop:.1} dB down");
        // The canceller ducks the bands both voices share, so about half is
        // as good as it gets, however loud the person is.
        let kept = energy(&clean[TALKS_FROM..]) / energy(&person);
        assert!(kept >= 0.4, "only {kept:.2} of the person kept");

        // The room check's pass marks.
        let voiced = voiced(&clean);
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

    #[test]
    fn a_bad_sample_does_not_spoil_what_follows() {
        let mut canceller = EchoCanceller::new();
        canceller.render(&[f32::NAN; FRAME]);
        canceller.capture(&[f32::INFINITY; FRAME]);
        let played = speech(1, 110.0, 1);
        let clean = cancel(&mut canceller, &played, &through_room(&played, 40));
        assert!(clean.iter().all(|s| s.is_finite()));
        assert!(canceller.stats().residual_likelihood.is_finite());
    }

    #[test]
    fn measuring_only_leaves_the_microphone_alone() {
        let played = speech(6, 110.0, 1);
        let heard = through_room(&played, 40);
        let mut off = EchoCanceller::measure_only();
        let same = cancel(&mut off, &played, &heard);
        for (a, b) in same.iter().zip(&heard) {
            assert!((a - b).abs() < 1e-4, "{a} vs {b}");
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
