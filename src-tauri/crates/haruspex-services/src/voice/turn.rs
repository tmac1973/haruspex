//! Tells whether someone has finished speaking or only paused, with pipecat's
//! Smart Turn v3.2.

use super::mel::{LogMel, BANDS, MOMENTS};
use crate::sync_util::LockExt;
use ort::session::Session;
use ort::value::Tensor;
use std::path::Path;
use std::sync::Mutex;

/// A score at or above this means the speaker has finished.
pub const FINISHED: f32 = 0.5;

/// Scores how likely it is that a speaker has finished.
pub trait TurnJudge: Send + Sync {
    /// 0 to 1, for speech that has just gone quiet, 16 kHz mono with the pause
    /// at its end. Only the last 8 s count.
    fn finished(&self, audio: &[f32]) -> Result<f32, String>;
}

/// Smart Turn, run in this process on one core. It takes about 25 ms, so call
/// it off the audio thread.
pub struct TurnDetector {
    session: Mutex<Session>,
    mel: LogMel,
}

impl TurnDetector {
    /// Reads the model file at `path` ([`crate::models::TURN_MODEL`]).
    pub fn load(path: &Path) -> Result<Self, String> {
        let failed = |e: String| format!("Couldn't load the turn detector: {e}");
        let session = Session::builder(&crate::onnx::environment()?)
            .map_err(|e| failed(e.to_string()))?
            .with_intra_threads(1)
            .map_err(|e| failed(e.to_string()))?
            .commit_from_file(path)
            .map_err(|e| failed(e.to_string()))?;
        Ok(Self {
            session: Mutex::new(session),
            mel: LogMel::new(),
        })
    }

    fn score(&self, audio: &[f32]) -> ort::Result<Option<f32>> {
        let picture = Tensor::from_array(([1, BANDS, MOMENTS], self.mel.draw(audio)))?;
        let mut session = self.session.lock_or_recover();
        let scores = session.run(ort::inputs![picture])?;
        let (_, scores) = scores[0].try_extract_tensor::<f32>()?;
        Ok(scores.first().copied())
    }
}

impl TurnJudge for TurnDetector {
    fn finished(&self, audio: &[f32]) -> Result<f32, String> {
        let score = self.score(audio);
        score
            .map_err(|e| format!("The turn detector failed: {e}"))?
            .ok_or_else(|| "The turn detector gave no score".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Speech made with VoxCPM2, ending in 200 ms of quiet, and whether the
    /// speaker has finished.
    const CLIPS: [(&str, &[u8], bool); 4] = [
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
    fn samples(wav: &[u8]) -> Vec<f32> {
        let (pairs, _) = wav[44..].as_chunks::<2>();
        let sample = |pair: &[u8; 2]| f32::from(i16::from_le_bytes(*pair)) / 32768.0;
        pairs.iter().map(sample).collect()
    }

    /// Needs the model, so it's `#[ignore]`d. From `src-tauri/`:
    /// `HARUSPEX_TURN_MODEL=<file> cargo test -p haruspex-services --lib \
    /// -- --ignored --nocapture tells_a_finished_sentence`
    #[test]
    #[ignore]
    fn tells_a_finished_sentence_from_a_pause() {
        let path = std::env::var_os("HARUSPEX_TURN_MODEL").expect("HARUSPEX_TURN_MODEL is set");
        let start = std::time::Instant::now();
        let detector = TurnDetector::load(Path::new(&path)).unwrap();
        println!("loaded in {:?}", start.elapsed());
        let mut wrong = vec![];
        for (words, wav, done) in CLIPS {
            let start = std::time::Instant::now();
            let score = detector.finished(&samples(wav)).unwrap();
            println!("{score:.3} in {:?}: {words}", start.elapsed());
            if (score >= FINISHED) != done {
                wrong.push(words);
            }
        }
        assert!(wrong.is_empty(), "wrong about {wrong:?}");
        assert!(detector.finished(&[]).unwrap().is_finite());
    }

    #[test]
    fn a_file_that_is_no_model_is_refused() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), b"<html>Not found</html>").unwrap();
        let refused = TurnDetector::load(file.path()).err().unwrap();
        assert!(refused.starts_with("Couldn't load the turn detector: "));
    }
}
