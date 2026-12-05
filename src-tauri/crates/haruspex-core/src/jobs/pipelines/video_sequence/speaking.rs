//! A speaking section as clips: its lines packed into windows no longer than
//! the speaking instance's longest clip, a line too long for one window split
//! at its pauses, and each window one S2V clip from the section's portrait
//! with the window's slice of the speech as its sound. Pure: the Speech stage
//! speaks the lines and passes their lengths and pauses in; before then, each
//! line's length is estimated at 150 words a minute.
//!
//! Ports `src/lib/sequence/spec/speaking.ts`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::spec::SpeakingSection;
use crate::job_video::{fit_clip, max_clip_frames, VideoLimits};

/// A pause in a spoken line, in the line's own seconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Silence {
    pub start: f64,
    pub end: f64,
}

/// A spoken line's WAV, as the Speech stage made it (`LineSpeech`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LineSpeech {
    /// Relative to the episode folder.
    pub file: String,
    pub secs: f64,
    /// The WAV's hash: a line spoken again gets a new one.
    pub hash: String,
    /// Its pauses, in its own seconds.
    pub silences: Vec<Silence>,
}

/// The speaking instance, and the lines spoken so far, by line id
/// (`Speaking`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Speaking {
    pub limits: VideoLimits,
    pub speech: Option<BTreeMap<String, LineSpeech>>,
}

/// One stretch of one line in a window (`WindowPart`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WindowPart {
    pub file: String,
    pub line_hash: String,
    pub from_secs: f64,
    pub to_secs: f64,
}

/// A window's sound: its parts joined end to end into `out` (`WindowAudio`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WindowAudio {
    pub parts: Vec<WindowPart>,
    /// Relative to the episode folder.
    pub out: String,
}

/// One window of a speaking section: its parts and how long they are.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Window {
    pub parts: Vec<WindowPart>,
    pub secs: f64,
}

const WORDS_PER_SECOND: f64 = 150.0 / 60.0;
/// No piece of a split line is shorter than this.
const MIN_PIECE: f64 = 1.0;

/// A line's length before it is spoken (`estimateLineSecs`): 150 words a
/// minute, at least a second.
pub fn estimate_line_secs(text: &str) -> f64 {
    let words = text.split_whitespace().count() as f64;
    (words / WORDS_PER_SECOND).max(1.0)
}

/// A spoken line's WAV path, relative to the episode folder (`lineFile`).
pub fn line_file(section: &str, n: usize) -> String {
    format!("narration/{section}-line-{n:02}.wav")
}

/// A window's WAV path, relative to the episode folder (`windowFile`).
pub fn window_file(section: &str, n: usize) -> String {
    format!("narration/{section}-win-{n:02}.wav")
}

/// The size, frame rate and longest clip of the speaking instance
/// (`speakingFormat`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpeakingFormat {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// The longest clip, in frames.
    pub frames: u32,
    /// The longest clip, in seconds.
    pub secs: f64,
}

/// The size, frame rate and longest clip of the speaking instance
/// (`speakingFormat`).
pub fn speaking_format(limits: &VideoLimits) -> SpeakingFormat {
    let fit = fit_clip(limits, "", None, false, 4);
    let cap = match max_clip_frames(limits, fit.width, fit.height) {
        Some(n) => u32::try_from(n).unwrap_or(u32::MAX),
        None => limits.max_frames.unwrap_or(limits.default_frames),
    };
    SpeakingFormat {
        width: fit.width,
        height: fit.height,
        fps: fit.fps,
        frames: cap,
        secs: f64::from(cap) / f64::from(fit.fps),
    }
}

/// `from`–`to` of a line cut into pieces of at most `cap` seconds
/// (`splitLine`): at the pause nearest the middle, else the middle, again
/// until each fits.
pub fn split_line(from: f64, to: f64, silences: &[Silence], cap: f64) -> Vec<(f64, f64)> {
    // A cap of nothing would never fit; the TS has no such guard.
    if to - from <= cap + 1e-6 || cap <= 0.0 {
        return vec![(from, to)];
    }
    let middle = (from + to) / 2.0;
    let mut cuts: Vec<f64> = silences
        .iter()
        .map(|s| (s.start + s.end) / 2.0)
        .filter(|t| t - from >= MIN_PIECE && to - t >= MIN_PIECE)
        .collect();
    cuts.sort_by(|a, b| (a - middle).abs().total_cmp(&(b - middle).abs()));
    let at = cuts.first().copied().unwrap_or(middle);
    let mut out = split_line(from, at, silences, cap);
    out.extend(split_line(at, to, silences, cap));
    out
}

/// The section's windows (`windowsOf`): parts in order, each window at most
/// `cap` seconds.
pub fn windows_of(section: &SpeakingSection, speaking: &Speaking, cap: f64) -> Vec<Window> {
    let mut windows: Vec<Window> = Vec::new();
    for (i, line) in section.lines.iter().enumerate() {
        let spoken = speaking.speech.as_ref().and_then(|s| s.get(&line.id));
        let secs = spoken.map_or_else(|| estimate_line_secs(&line.text), |s| s.secs);
        let file = spoken.map_or_else(|| line_file(&section.id, i + 1), |s| s.file.clone());
        let silences = spoken.map(|s| s.silences.as_slice()).unwrap_or(&[]);
        for (from, to) in split_line(0.0, secs, silences, cap) {
            let len = to - from;
            let part = WindowPart {
                file: file.clone(),
                line_hash: spoken.map(|s| s.hash.clone()).unwrap_or_default(),
                from_secs: from,
                to_secs: to,
            };
            match windows.last_mut() {
                Some(last) if last.secs + len <= cap + 1e-6 => {
                    last.parts.push(part);
                    last.secs += len;
                }
                _ => windows.push(Window {
                    parts: vec![part],
                    secs: len,
                }),
            }
        }
    }
    windows
}
