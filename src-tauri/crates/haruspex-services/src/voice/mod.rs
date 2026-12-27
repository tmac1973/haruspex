//! What listening and speaking are built from: resampling to 16 kHz,
//! splitting speech into phrases, telling a finished sentence from a pause,
//! and taking Haruspex's own voice out of what the microphone hears. Nothing
//! here opens an audio device.

mod alike;
mod ears;
pub mod echo;
pub mod engine;
pub mod events;
mod in_words;
mod listener;
pub mod mel;
pub mod pieces;
pub mod resample;
pub mod segmenter;
mod self_echo;
pub mod silence;
pub mod sinc;
pub mod speech;
pub mod synth;
#[cfg(test)]
pub(crate) mod test_room;
mod text_pieces;
pub mod turn;

/// Scores how likely each 16 ms frame is to hold a voice.
pub use earshot::Detector;
