//! Whisper's picture of speech, a log-mel spectrogram, which the turn detector
//! was trained on.

use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use std::sync::Arc;

/// Pitch bands in the picture, low to high.
pub const BANDS: usize = 80;
/// Moments in the picture, one every 10 ms.
pub const MOMENTS: usize = 800;

const RATE: f32 = 16_000.0;
/// Samples between two moments.
const HOP: usize = 160;
/// Samples each moment looks at.
const WINDOW: usize = 400;
/// Frequencies the transform tells apart, 40 Hz each.
const BINS: usize = WINDOW / 2 + 1;
/// Samples in the whole picture: 8 s.
const SAMPLES: usize = MOMENTS * HOP;

/// Draws the last 8 s of a recording.
pub struct LogMel {
    fft: Arc<dyn Fft<f32>>,
    window: [f32; WINDOW],
    /// Per band, the first frequency it holds and the weight of each from there.
    bands: Vec<(usize, Vec<f32>)>,
}

impl Default for LogMel {
    fn default() -> Self {
        Self::new()
    }
}

impl LogMel {
    pub fn new() -> Self {
        // A periodic Hann window, as Whisper has it: the 401st sample would be 0.
        let window = std::array::from_fn(|i| {
            0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / WINDOW as f32).cos()
        });
        Self {
            fft: FftPlanner::new().plan_fft_forward(WINDOW),
            window,
            bands: bands(),
        }
    }

    /// The last 8 s of `audio`, 16 kHz mono, with silence in front of a shorter
    /// one: [`BANDS`] rows of [`MOMENTS`], lowest band first.
    pub fn draw(&self, audio: &[f32]) -> Vec<f32> {
        let audio = even_loudness(audio);
        let mut picture = vec![0.0f32; BANDS * MOMENTS];
        let mut wave = [Complex32::default(); WINDOW];
        let mut scratch = vec![Complex32::default(); self.fft.get_inplace_scratch_len()];
        for moment in 0..MOMENTS {
            for (i, (w, shape)) in wave.iter_mut().zip(&self.window).enumerate() {
                *w = (audio[mirrored(moment * HOP + i)] * shape).into();
            }
            self.fft.process_with_scratch(&mut wave, &mut scratch);
            for (band, (from, weights)) in self.bands.iter().enumerate() {
                let bins = wave[*from..].iter().zip(weights);
                let power: f32 = bins.map(|(w, weight)| w.norm_sqr() * weight).sum();
                picture[band * MOMENTS + moment] = power.max(1e-10).log10();
            }
        }
        // Nothing is more than 80 dB below the loudest spot.
        let floor = picture.iter().copied().fold(f32::MIN, f32::max) - 8.0;
        for spot in &mut picture {
            *spot = (spot.max(floor) + 4.0) / 4.0;
        }
        picture
    }
}

/// The last 8 s of `audio`, silence first, moved and scaled to a mean of 0 and
/// a variance of 1, so a quiet microphone draws the same picture.
fn even_loudness(audio: &[f32]) -> Vec<f32> {
    let last = &audio[audio.len().saturating_sub(SAMPLES)..];
    let count = SAMPLES as f64;
    let mean = last.iter().map(|s| f64::from(*s)).sum::<f64>() / count;
    let squares: f64 = last.iter().map(|s| f64::from(*s).powi(2)).sum();
    let spread = (squares / count - mean * mean + 1e-7).sqrt();
    let mut even = vec![(-mean / spread) as f32; SAMPLES - last.len()];
    even.extend(
        last.iter()
            .map(|s| ((f64::from(*s) - mean) / spread) as f32),
    );
    even
}

/// Which sample stands at `at`, counted from half a window before the first
/// one: past either end the audio runs backwards.
fn mirrored(at: usize) -> usize {
    let at = at.abs_diff(WINDOW / 2);
    if at < SAMPLES {
        at
    } else {
        2 * (SAMPLES - 1) - at
    }
}

/// Slaney's mel scale: even steps up to 1 kHz, even ratios above.
fn mel_to_hz(mel: f32) -> f32 {
    if mel < 15.0 {
        mel * 200.0 / 3.0
    } else {
        1000.0 * ((mel - 15.0) * 6.4f32.ln() / 27.0).exp()
    }
}

/// The edges and middles of the bands in Hz: each band is a triangle that
/// peaks where its neighbours reach zero.
fn corners() -> Vec<f32> {
    let top = 15.0 + (RATE / 2.0 / 1000.0).ln() * 27.0 / 6.4f32.ln();
    let steps = BANDS + 1;
    let corner = |i| mel_to_hz(top * i as f32 / steps as f32);
    (0..=steps).map(corner).collect()
}

/// The triangles, each scaled to the same area.
fn bands() -> Vec<(usize, Vec<f32>)> {
    let band = |corner: &[f32]| {
        let (low, middle, high) = (corner[0], corner[1], corner[2]);
        let weight = |bin: usize| {
            let hz = bin as f32 * RATE / WINDOW as f32;
            let slope = ((hz - low) / (middle - low)).min((high - hz) / (high - middle));
            slope * 2.0 / (high - low)
        };
        let first = (0..BINS).find(|b| weight(*b) > 0.0).unwrap_or(0);
        let weights = (first..BINS).map(weight).take_while(|w| *w > 0.0);
        (first, weights.collect())
    };
    corners().windows(3).map(band).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, seconds: f32, volume: f32) -> Vec<f32> {
        let sample = |i| volume * (std::f32::consts::TAU * hz * i as f32 / RATE).sin();
        (0..(seconds * RATE) as usize).map(sample).collect()
    }

    /// The strongest band at `moment`.
    fn peak(picture: &[f32], moment: usize) -> usize {
        let at = |band: &usize| picture[band * MOMENTS + moment];
        (0..BANDS)
            .max_by(|a, b| at(a).total_cmp(&at(b)))
            .expect("there are bands")
    }

    #[test]
    fn a_tone_shows_in_the_band_that_holds_it() {
        let mel = LogMel::new();
        let corners = corners();
        for hz in [200.0, 1000.0, 4000.0] {
            let band = peak(&mel.draw(&tone(hz, 8.0, 0.5)), 400);
            assert!(
                (corners[band]..corners[band + 2]).contains(&hz),
                "{hz} Hz showed in band {band}"
            );
        }
    }

    #[test]
    fn every_band_holds_a_frequency() {
        let bands = bands();
        assert_eq!(bands.len(), BANDS);
        assert!(bands.iter().all(|(_, weights)| !weights.is_empty()));
    }

    #[test]
    fn silence_and_long_audio_give_a_finite_picture() {
        let mel = LogMel::new();
        for audio in [vec![], vec![0.0; 1000], tone(300.0, 20.0, 0.5)] {
            let picture = mel.draw(&audio);
            assert_eq!(picture.len(), BANDS * MOMENTS);
            assert!(picture.iter().all(|spot| spot.is_finite()));
        }
    }

    #[test]
    fn only_the_last_8_seconds_matter() {
        let mel = LogMel::new();
        let last = tone(300.0, 8.0, 0.5);
        let mut long = tone(2000.0, 12.0, 0.9);
        long.extend(&last);
        assert_eq!(mel.draw(&long), mel.draw(&last));
    }

    #[test]
    fn short_audio_stands_at_the_end() {
        let mel = LogMel::new();
        let picture = mel.draw(&tone(1000.0, 1.0, 0.5));
        let loudest = |moment| picture[peak(&picture, moment) * MOMENTS + moment];
        assert!(loudest(750) > loudest(650) + 1.0);
    }

    #[test]
    fn a_quiet_microphone_draws_the_same_picture() {
        let mel = LogMel::new();
        let (loud, quiet) = (tone(300.0, 8.0, 0.5), tone(300.0, 8.0, 0.05));
        let pairs = mel.draw(&loud).into_iter().zip(mel.draw(&quiet));
        for (a, b) in pairs {
            assert!((a - b).abs() < 0.01, "{a} vs {b}");
        }
    }
}
