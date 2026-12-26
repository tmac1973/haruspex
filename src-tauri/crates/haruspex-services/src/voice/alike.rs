//! Tells whether the microphone hears what was just played.
//!
//! An echo is the sound that was played, a moment later. A person isn't, even
//! if they speak at the same time in a similar voice.

use super::echo::RATE;
use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use std::sync::Arc;

/// Samples of the microphone that are compared (512 ms).
pub const HEARD: usize = 8192;
/// The latest that an echo comes (500 ms).
const LATEST: usize = RATE as usize / 2;
/// Samples of what was played that they are compared with.
pub const PLAYED: usize = HEARD + LATEST;
/// The transform's length, which holds all of what was played.
const SIZE: usize = 16384;
/// Small speakers play little under this, and rooms swallow what is above.
const BAND: std::ops::Range<f32> = 300.0..4000.0;

pub struct Alike {
    there: Arc<dyn Fft<f32>>,
    back: Arc<dyn Fft<f32>>,
}

impl Alike {
    pub fn new() -> Self {
        let mut planner = FftPlanner::new();
        Self {
            there: planner.plan_fft_forward(SIZE),
            back: planner.plan_fft_inverse(SIZE),
        }
    }

    /// How much the best match between the two stands out, over all the times
    /// that an echo may take: about 5 when they have nothing in common. Both
    /// end at the same moment.
    pub fn score(&self, heard: &[f32; HEARD], played: &[f32; PLAYED]) -> f32 {
        let turn = std::f32::consts::TAU / HEARD as f32;
        let faded = heard.iter().enumerate();
        let faded = faded.map(|(i, s)| s * (0.5 - 0.5 * (turn * i as f32).cos()));
        let heard = self.spectrum(faded);
        let played = self.spectrum(played.iter().copied());
        let mut both: Vec<Complex32> = heard
            .iter()
            .zip(&played)
            .enumerate()
            .map(|(i, (heard, played))| {
                let hertz = i.min(SIZE - i) as f32 * RATE as f32 / SIZE as f32;
                let common = heard.conj() * played;
                // Else the loudest tones of the two voices would decide.
                let evened = (common.norm() + 1e-12).powf(-0.7);
                common * if BAND.contains(&hertz) { evened } else { 0.0 }
            })
            .collect();
        self.back.process(&mut both);
        let matches = &both[..=LATEST];
        let mean = matches.iter().map(|m| m.re * m.re).sum::<f32>() / matches.len() as f32;
        let best = matches.iter().fold(0.0f32, |best, m| best.max(m.re.abs()));
        best / (mean.sqrt() + 1e-12)
    }

    fn spectrum(&self, samples: impl Iterator<Item = f32>) -> Vec<Complex32> {
        let mut all: Vec<_> = samples.map(Complex32::from).collect();
        all.resize(SIZE, Complex32::default());
        self.there.process(&mut all);
        all
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_room::{self, speech, through_room};
    use super::*;

    /// The score of each half second, when `heard` is what the microphone
    /// heard while `played` was played.
    fn scores(heard: &[f32], played: &[f32]) -> Vec<f32> {
        let alike = Alike::new();
        let ends = (PLAYED..=heard.len().min(played.len())).step_by(HEARD);
        let score = |end| {
            let heard = heard[..end].last_chunk().unwrap();
            alike.score(heard, played[..end].last_chunk().unwrap())
        };
        ends.map(score).collect()
    }

    #[test]
    fn an_echo_is_like_what_was_played() {
        let played = speech(10, 110.0, 1);
        for delay in [0, 40, 250, 450] {
            let scores = scores(&through_room(&played, delay), &played);
            assert!(scores.iter().all(|s| *s >= 9.0), "{delay} ms: {scores:?}");
        }
        // Later than an echo comes.
        let scores = scores(&through_room(&played, 700), &played);
        assert!(scores.iter().all(|s| *s < 9.0), "{scores:?}");
    }

    #[test]
    fn a_person_is_not() {
        let played = speech(10, 110.0, 1);
        for (words, wav, _) in test_room::CLIPS {
            let scores = scores(&test_room::samples(wav), &played);
            assert!(scores.iter().all(|s| *s < 9.0), "{words}: {scores:?}");
        }
        // Not even with the same voice.
        let other = scores(&speech(10, 110.0, 2), &played);
        assert!(other.iter().all(|s| *s < 9.0), "{other:?}");
    }

    #[test]
    fn nothing_is_like_silence() {
        let (nothing, voice) = (vec![0.0; 5 * PLAYED], speech(5, 110.0, 1));
        for (heard, played) in [(&nothing, &voice), (&voice, &nothing), (&nothing, &nothing)] {
            assert!(scores(heard, played).iter().all(|s| *s < 9.0));
        }
    }
}
