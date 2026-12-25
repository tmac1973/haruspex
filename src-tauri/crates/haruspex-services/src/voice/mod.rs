//! What listening and speaking are built from: resampling to 16 kHz,
//! splitting speech into phrases, telling a finished sentence from a pause,
//! and taking Haruspex's own voice out of what the microphone hears. Nothing
//! here opens an audio device.

pub mod echo;
pub mod mel;
pub mod resample;
pub mod segmenter;
pub mod sinc;
pub mod turn;

/// Scores how likely each 16 ms frame is to hold a voice.
pub use earshot::Detector;
