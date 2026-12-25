//! What of a recording is worth writing down: nothing when nobody speaks, and
//! a long one in pieces cut at its pauses. Cohere's Nano ([`crate::stt`])
//! makes up words for silence and refuses more than about 30 s at once.

use std::ops::Range;

use super::segmenter::{FRAME, VOICE_THRESHOLD};
use super::Detector;

const RATE: usize = 16_000;
/// Fewer voiced frames than this (160 ms) is no speech.
const LEAST_VOICED: usize = 10;
/// The longest piece: 28 s.
const LONGEST: usize = 28 * RATE / FRAME;
/// A piece is cut no earlier than this: 15 s.
const EARLIEST: usize = 15 * RATE / FRAME;
/// Without a pause, the cut is somewhere in the piece's last 2 s.
const LAST_RESORT: usize = 2 * RATE / FRAME;
/// Fewer quiet frames than this (about 100 ms) is a gap inside a word.
const PAUSE: usize = 6;

/// The stretches of `samples` (16 kHz) that hold a voice, in order, each at
/// most 28 s: empty when nobody speaks.
pub fn pieces_with_voice(samples: &[f32]) -> Vec<Range<usize>> {
    let voiced = voiced_frames(samples);
    split_at_pauses(&voiced, |frame| energy(&samples[frame * FRAME..][..FRAME]))
        .into_iter()
        .filter(|piece| has_voice(&voiced[piece.clone()]))
        .map(|piece| {
            // What is left over after the last whole frame goes with it.
            let last = piece.end == voiced.len();
            let end = if last {
                samples.len()
            } else {
                piece.end * FRAME
            };
            piece.start * FRAME..end
        })
        .collect()
}

/// Whether each whole frame holds a voice.
fn voiced_frames(samples: &[f32]) -> Vec<bool> {
    let mut detector = Detector::default_boxed();
    let (frames, _) = samples.as_chunks::<FRAME>();
    frames
        .iter()
        .map(|frame| {
            // earshot panics on anything outside -1..1.
            let frame = frame.map(|s| s.clamp(-1.0, 1.0));
            detector.predict_f32(&frame) >= VOICE_THRESHOLD
        })
        .collect()
}

fn has_voice(voiced: &[bool]) -> bool {
    voiced.iter().filter(|v| **v).count() >= LEAST_VOICED
}

fn energy(frame: &[f32]) -> f32 {
    frame.iter().map(|s| s * s).sum()
}

/// `voiced` in stretches of at most [`LONGEST`] frames, cut in the middle of
/// the longest pause between 15 and 28 s, or, with none, at the quietest
/// frame of the last 2 s.
fn split_at_pauses(voiced: &[bool], energy: impl Fn(usize) -> f32) -> Vec<Range<usize>> {
    let mut pieces = Vec::new();
    let mut start = 0;
    while voiced.len() - start > LONGEST {
        let window = start + EARLIEST..start + LONGEST;
        let cut = longest_pause(voiced, window.clone()).unwrap_or_else(|| {
            (window.end - LAST_RESORT..window.end)
                .min_by(|a, b| energy(*a).total_cmp(&energy(*b)))
                .unwrap_or(window.end)
        });
        pieces.push(start..cut);
        start = cut;
    }
    pieces.push(start..voiced.len());
    pieces
}

/// The middle of the longest pause inside `window`.
fn longest_pause(voiced: &[bool], window: Range<usize>) -> Option<usize> {
    let mut best: Option<Range<usize>> = None;
    let mut from = window.start;
    let voices = window.clone().filter(|at| voiced[*at]);
    for at in voices.chain([window.end]) {
        let quiet = from..at;
        if quiet.len() >= PAUSE && best.as_ref().is_none_or(|b| quiet.len() > b.len()) {
            best = Some(quiet);
        }
        from = at + 1;
    }
    best.map(|b| b.start + b.len() / 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: usize = RATE / FRAME;

    /// "No, use the other file."
    fn sentence() -> Vec<f32> {
        let (_, wav, _) = super::super::test_room::CLIPS[1];
        super::super::test_room::samples(wav)
    }

    /// Frames that are voiced except in `pauses`.
    fn speech(frames: usize, pauses: &[Range<usize>]) -> Vec<bool> {
        (0..frames)
            .map(|f| !pauses.iter().any(|p| p.contains(&f)))
            .collect()
    }

    fn cuts(voiced: &[bool]) -> Vec<usize> {
        let pieces = split_at_pauses(voiced, |_| 1.0);
        assert_eq!(pieces.first().unwrap().start, 0);
        assert_eq!(pieces.last().unwrap().end, voiced.len());
        assert!(pieces.windows(2).all(|w| w[0].end == w[1].start));
        assert!(pieces.iter().all(|p| p.len() <= LONGEST));
        pieces[1..].iter().map(|p| p.start).collect()
    }

    #[test]
    fn silence_and_noise_hold_no_voice() {
        assert!(pieces_with_voice(&vec![0.0; 3 * RATE]).is_empty());
        let mut seed = 1u32;
        let hiss: Vec<f32> = (0..3 * RATE)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 16) as f32 / 65_536.0 * 0.02 - 0.01
            })
            .collect();
        assert!(pieces_with_voice(&hiss).is_empty());
        assert!(pieces_with_voice(&[]).is_empty());
    }

    #[test]
    fn a_short_recording_stays_whole() {
        let samples = sentence();
        assert_eq!(pieces_with_voice(&samples), vec![0..samples.len(); 1]);
    }

    #[test]
    fn a_long_one_is_cut_in_the_middle_of_its_longest_pause() {
        let short = 16 * SECOND..16 * SECOND + 10;
        let long = 20 * SECOND..20 * SECOND + 30;
        // Longer still, but before 15 s.
        let early = 5 * SECOND..7 * SECOND;
        let voiced = speech(40 * SECOND, &[early, short, long]);
        assert_eq!(cuts(&voiced), [20 * SECOND + 15]);
        assert!(cuts(&speech(LONGEST, &[])).is_empty());
    }

    #[test]
    fn without_a_pause_it_is_cut_at_the_quietest_moment_near_the_end() {
        let voiced = speech(30 * SECOND, &[]);
        let quiet = LONGEST - SECOND;
        let pieces = split_at_pauses(&voiced, |f| if f == quiet { 0.1 } else { 1.0 });
        assert_eq!(pieces, [0..quiet, quiet..voiced.len()]);
        // Quieter, but too early to cut at.
        let early = LONGEST - LAST_RESORT - 1;
        let pieces = split_at_pauses(&voiced, |f| match f {
            f if f == early => 0.0,
            f if f == quiet => 0.1,
            _ => 1.0,
        });
        assert_eq!(pieces[0].end, quiet);
    }

    /// 150 s of speech: every sample is in one piece, in order, but for
    /// pieces nobody speaks in.
    #[test]
    fn every_word_of_a_long_recording_is_in_one_piece() {
        let mut samples = Vec::new();
        while samples.len() < 150 * RATE {
            samples.extend(sentence());
            samples.extend(vec![0.0; RATE / 2]);
        }
        let pieces = pieces_with_voice(&samples);
        assert!(pieces.len() >= 6, "{pieces:?}");
        assert!(pieces.iter().all(|p| p.len() <= 28 * RATE + FRAME));
        assert_eq!(pieces[0].start, 0);
        assert_eq!(pieces.last().unwrap().end, samples.len());
        for pair in pieces.windows(2) {
            assert_eq!(pair[0].end, pair[1].start);
            // The cut is in the quiet between two sentences.
            let around = &samples[pair[0].end - FRAME..pair[0].end + FRAME];
            assert!(energy(around) < 0.01, "cut in speech at {}", pair[0].end);
        }
    }
}
