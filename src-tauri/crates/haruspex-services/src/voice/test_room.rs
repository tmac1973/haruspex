//! For tests: speech, and a room that carries it from the speakers to the
//! microphone.

use super::echo::RATE;

pub const SECOND: usize = RATE as usize;

/// A small seeded generator, so every run hears the same room.
pub struct Noise(pub u32);

impl Noise {
    /// Evenly spread between -1 and 1.
    pub fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
}

/// Something shaped like speech: syllables of a wavering, breathy voice
/// and its harmonics, or of hiss, with a pause now and then.
pub fn speech(seconds: usize, pitch: f32, seed: u32) -> Vec<f32> {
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

/// How a sound gets from the speakers to the microphone: straight after
/// `delay_ms`, then as fading reflections, for 150 ms unless told otherwise.
pub struct Room {
    paths: Vec<(usize, f32)>,
    noise: Noise,
}

impl Room {
    pub fn new(delay_ms: usize) -> Self {
        Self::ringing(delay_ms, 150)
    }

    /// A room whose reflections take `tail_ms` to fade.
    pub fn ringing(delay_ms: usize, tail_ms: usize) -> Self {
        let mut noise = Noise(77);
        let delay = delay_ms * SECOND / 1000;
        let tail = tail_ms * SECOND / 1000;
        let mut paths = vec![(delay, 0.5f32)];
        // One reflection in every 8 samples is dense enough to sound like a
        // room, and keeps the test quick without optimisation.
        for start in (1..tail).step_by(8) {
            let at = start + ((noise.next() + 1.0) * 3.9) as usize;
            let fade = (-6.0 * at as f32 / tail as f32).exp();
            paths.push((delay + at, 0.12 * noise.next() * fade));
        }
        Self { paths, noise }
    }

    /// What the microphone hears at `at`, when `played` is all that was
    /// played.
    pub fn hear(&mut self, played: &[f32], at: std::ops::Range<usize>) -> Vec<f32> {
        let noise = &mut self.noise;
        let mut heard: Vec<f32> = at.clone().map(|_| 0.0005 * noise.next()).collect();
        for (delay, gain) in &self.paths {
            let late = delay.saturating_sub(at.start);
            let from = (at.start + late - delay).min(played.len());
            for (h, p) in heard.iter_mut().skip(late).zip(&played[from..]) {
                *h += p * gain;
            }
        }
        heard
    }
}

/// What a microphone hears of `played`.
pub fn through_room(played: &[f32], delay_ms: usize) -> Vec<f32> {
    Room::new(delay_ms).hear(played, 0..played.len())
}

/// Speech made with VoxCPM2, ending in 200 ms of quiet, and whether the
/// speaker has finished.
pub const CLIPS: [(&str, &[u8], bool); 4] = [
    (
        "What time is it in Tokyo?",
        include_bytes!("../../tests/fixtures/voice/finished-question.wav"),
        true,
    ),
    (
        "No, use the other file.",
        include_bytes!("../../tests/fixtures/voice/finished-correction.wav"),
        true,
    ),
    (
        "Send an email to my landlord saying that…",
        include_bytes!("../../tests/fixtures/voice/unfinished-email.wav"),
        false,
    ),
    (
        "So the thing I'm trying to do is…",
        include_bytes!("../../tests/fixtures/voice/unfinished-thought.wav"),
        false,
    ),
];

/// The samples of a 16-bit mono WAV with nothing after its header but them.
pub fn samples(wav: &[u8]) -> Vec<f32> {
    let (pairs, _) = wav[44..].as_chunks::<2>();
    let sample = |pair: &[u8; 2]| f32::from(i16::from_le_bytes(*pair)) / 32768.0;
    pairs.iter().map(sample).collect()
}
