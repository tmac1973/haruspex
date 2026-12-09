//! The part of the audio cache an HTTP server needs: serving a byte range of
//! a cached file. The cache itself is the app's (`src-tauri/src/audio_cache/`).

pub mod range;
