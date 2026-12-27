//! Notices a microphone that sends no sound at all. A muted one does that, and
//! so does PipeWire in place of one that was unplugged. A quiet room never does.

/// Below this (-120 dBFS) there is no sound. A muted microphone gives zeros,
/// but a filter on the way can leave a trace of what it heard before.
/// `voiceWorklet.js` and `browserMic.ts` have the same number.
const NO_SOUND: f32 = 1e-6;
/// How long there has to be no sound, in seconds. A Bluetooth headset can take
/// 2 s to begin with its microphone.
const SILENT_FOR: u32 = 4;

/// Whether there is no sound at all in these samples.
pub fn is_silent(samples: &[f32]) -> bool {
    samples.iter().all(|s| s.abs() < NO_SOUND)
}

/// Follows a microphone that is open.
pub struct Silence {
    /// So many samples without a sound are to be told of.
    most: usize,
    silent: usize,
    told: bool,
}

impl Silence {
    /// For a microphone at `rate`.
    pub fn new(rate: u32) -> Self {
        Self {
            most: (rate * SILENT_FOR) as usize,
            silent: 0,
            told: false,
        }
    }

    /// Takes what the microphone sends next. True when the user is to be told
    /// that it sends no sound: once, until sound has come back.
    pub fn hears(&mut self, samples: &[f32]) -> bool {
        if !is_silent(samples) {
            self.silent = 0;
            self.told = false;
            return false;
        }
        self.silent += samples.len();
        let tell = self.silent >= self.most && !self.told;
        self.told |= tell;
        tell
    }

    /// Something came that says nothing about the microphone, so the silence
    /// has to begin again.
    pub fn start_over(&mut self) {
        self.silent = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 1000;

    /// How often it tells in `ms` of a sound this loud, in blocks of 10 ms.
    fn tells(silence: &mut Silence, ms: usize, level: f32) -> usize {
        (0..ms / 10)
            .filter(|_| silence.hears(&[level, -level].repeat(5)))
            .count()
    }

    #[test]
    fn a_muted_start_is_told_once() {
        let mut silence = Silence::new(RATE);
        assert_eq!(tells(&mut silence, 3990, 0.0), 0);
        assert_eq!(tells(&mut silence, 10, 0.0), 1);
        assert_eq!(tells(&mut silence, 600_000, 0.0), 0);
    }

    #[test]
    fn it_is_told_again_only_after_sound_has_come_back() {
        let mut silence = Silence::new(RATE);
        // The quietest room: the last bit of 16.
        let room = 1.0 / 32768.0;
        for _ in 0..3 {
            assert_eq!(tells(&mut silence, 60_000, room), 0);
            assert_eq!(tells(&mut silence, 60_000, 0.0), 1);
        }
    }

    #[test]
    fn a_short_silence_is_nothing_however_often_it_comes() {
        let mut silence = Silence::new(RATE);
        for _ in 0..20 {
            assert_eq!(tells(&mut silence, 3500, 0.0), 0);
            assert_eq!(tells(&mut silence, 10, 0.1), 0);
        }
    }

    #[test]
    fn starting_over_takes_the_whole_time_again_and_repeats_nothing() {
        let mut silence = Silence::new(RATE);
        assert_eq!(tells(&mut silence, 3500, 0.0), 0);
        silence.start_over();
        assert_eq!(tells(&mut silence, 3500, 0.0), 0);
        assert_eq!(tells(&mut silence, 500, 0.0), 1);
        silence.start_over();
        assert_eq!(tells(&mut silence, 60_000, 0.0), 0);
    }

    #[test]
    fn the_trace_that_a_filter_leaves_is_no_sound() {
        assert!(is_silent(&[1e-7, -1e-30, 0.0]));
        assert!(!is_silent(&[0.0, 0.0, -1.0 / 32768.0]));
        assert!(is_silent(&[]));
    }
}
