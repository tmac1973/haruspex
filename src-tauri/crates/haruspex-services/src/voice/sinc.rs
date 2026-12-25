//! Band-limited resampling of a live stream. The echo canceller compares
//! what was played with what the microphone heard, each resampled from its
//! own rate, so sound above 8 kHz must not fold back into the band
//! differently on each side, as it does with `StreamResampler`.

/// Filter taps per output sample, for input at up to 48 kHz.
const TAPS: usize = 32;
/// The rate `TAPS` is meant for; faster input gets proportionally more.
const TAPS_RATE: u32 = 48_000;
/// Where the filter cuts off, as a share of the lower of the two rates:
/// 7.2 kHz when going to 16 kHz.
const CUTOFF: f64 = 0.45;

/// Resamples across chunk boundaries with a Hann-windowed sinc. The same
/// input gives the same output however it is cut into chunks. Output lags
/// input by half the filter: 16 samples at the input's rate.
pub struct SincResampler {
    /// Whole output steps are `step / phases` input samples apart.
    step: usize,
    phases: usize,
    taps: usize,
    /// `phases` filters of `taps` weights, one for each position an output
    /// sample can have between two input samples.
    weights: Vec<f32>,
    /// Input still needed, starting with half a filter of silence.
    input: Vec<f32>,
    /// Where in `input` the next output's filter starts, and its phase.
    at: usize,
    phase: usize,
}

impl SincResampler {
    pub fn new(from_rate: u32, to_rate: u32) -> Self {
        let divisor = gcd(from_rate, to_rate);
        let step = (from_rate / divisor) as usize;
        let phases = (to_rate / divisor) as usize;
        let taps = TAPS * from_rate.div_ceil(TAPS_RATE).max(1) as usize;
        let half = taps / 2;
        let cutoff = CUTOFF * f64::from(from_rate.min(to_rate)) / f64::from(from_rate);

        let mut weights = Vec::with_capacity(phases * taps);
        for phase in 0..phases {
            let offset = phase as f64 / phases as f64;
            let filter: Vec<f64> = (0..taps)
                .map(|tap| {
                    let x = tap as f64 - (half - 1) as f64 - offset;
                    let window = 0.5 + 0.5 * (std::f64::consts::PI * x / half as f64).cos();
                    sinc(2.0 * cutoff * x) * window
                })
                .collect();
            let sum: f64 = filter.iter().sum();
            weights.extend(filter.iter().map(|w| (w / sum) as f32));
        }

        Self {
            step,
            phases,
            taps,
            weights,
            input: vec![0.0; half - 1],
            at: 0,
            phase: 0,
        }
    }

    /// Append the resampled `input` to `out`.
    pub fn push(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if self.step == self.phases {
            out.extend_from_slice(input);
            return;
        }
        self.input.extend_from_slice(input);
        while let Some(window) = self.input.get(self.at..self.at + self.taps) {
            let filter = &self.weights[self.phase * self.taps..][..self.taps];
            out.push(window.iter().zip(filter).map(|(s, w)| s * w).sum());
            self.phase += self.step;
            self.at += self.phase / self.phases;
            self.phase %= self.phases;
        }
        // `at` can be past the end when the step is longer than the filter.
        let done = self.at.min(self.input.len());
        self.input.drain(..done);
        self.at -= done;
    }
}

fn sinc(x: f64) -> f64 {
    if x == 0.0 {
        1.0
    } else {
        (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
    }
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f64, rate: u32, seconds: f64) -> Vec<f32> {
        (0..(f64::from(rate) * seconds) as usize)
            .map(|i| (std::f64::consts::TAU * hz * i as f64 / f64::from(rate)).sin() as f32 * 0.5)
            .collect()
    }

    fn resample(input: &[f32], from: u32, chunk: usize) -> Vec<f32> {
        let mut r = SincResampler::new(from, 16_000);
        let mut out = Vec::new();
        for c in input.chunks(chunk) {
            r.push(c, &mut out);
        }
        out
    }

    /// Level in dB of the part away from both ends.
    fn level(samples: &[f32]) -> f64 {
        let middle = &samples[100..samples.len() - 100];
        let power = middle.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>();
        10.0 * (power / middle.len() as f64).log10()
    }

    #[test]
    fn chunks_do_not_change_the_output() {
        for rate in [24_000, 32_000, 44_100, 48_000, 96_000, 192_000] {
            let input = tone(900.0, rate, 0.2);
            let whole = resample(&input, rate, input.len());
            assert_eq!(whole, resample(&input, rate, 1), "{rate} Hz");
            assert_eq!(whole, resample(&input, rate, 333), "{rate} Hz");
            // 0.2 s, less the half filter still waiting for more input.
            assert!((3180..=3200).contains(&whole.len()), "{}", whole.len());
        }
    }

    #[test]
    fn speech_sounds_come_out_in_place_from_every_rate() {
        for rate in [8_000, 24_000, 32_000, 44_100, 48_000, 96_000, 192_000] {
            for hz in [200.0, 1_000.0, 3_000.0] {
                let want = tone(hz, 16_000, 0.2);
                let got = resample(&tone(hz, rate, 0.2), rate, 480);
                for (a, b) in want.iter().zip(&got).skip(100).take(2_900) {
                    assert!((a - b).abs() < 0.01, "{hz} Hz from {rate}: {a} vs {b}");
                }
            }
        }
    }

    #[test]
    fn sound_above_the_band_does_not_fold_back() {
        for rate in [44_100, 48_000, 96_000, 192_000] {
            for hz in [10_500.0, 13_000.0, 19_000.0] {
                let input = tone(hz, rate, 0.2);
                let drop = level(&input) - level(&resample(&input, rate, 480));
                assert!(drop > 40.0, "{hz} Hz from {rate}: only {drop:.1} dB down");
            }
        }
    }

    #[test]
    fn sixteen_khz_passes_through() {
        assert_eq!(resample(&[0.1, 0.2, 0.3], 16_000, 2), vec![0.1, 0.2, 0.3]);
    }
}
