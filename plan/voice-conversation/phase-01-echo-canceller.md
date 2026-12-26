# Phase 01 — Echo canceller, proven in a real room

**Depends on:** nothing · **Enables:** 02, 03, 04, 05, 13

## Goal
An `EchoCanceller` in `haruspex-services` that takes what the speakers play and what the mic
hears, and returns the mic without Haruspex's own voice. It comes with a command-line room
check, so real speakers are tried before anything is built on top of it.

A throwaway test on 2026-12-24 with sonora 0.3.0 at 16 kHz mono (simulated room, 40–450 ms
delay, distortion, 50 ppm clock drift) gave about 50 dB less echo, 0 of 1000 voiced frames in
the far-end-only stretch, 1–8 of 187 in the first 3 s, and 0.11 s of CPU for 40 s of audio.
With someone talking over it, 74–177 of 210 frames were still voiced.

## Files touched
- `src-tauri/crates/haruspex-services/Cargo.toml`: add `sonora = "0.3"` (BSD-3-Clause, pure
  Rust) and `earshot = "1.2.2"` (moved from the app).
- `src-tauri/crates/haruspex-services/src/lib.rs`: `pub mod voice;`.
- `src-tauri/crates/haruspex-services/src/voice/mod.rs`: new module.
- `src-tauri/crates/haruspex-services/src/voice/segmenter.rs`, `voice/resample.rs`: moved from
  `src-tauri/src/voice_listen/`, unchanged apart from visibility.
- `src-tauri/crates/haruspex-services/src/voice/sinc.rs`: new `SincResampler`.
- `src-tauri/crates/haruspex-services/src/voice/echo.rs`: new `EchoCanceller`.
- `src-tauri/src/voice_listen/mod.rs`: import both moved modules from services.
- `src-tauri/Cargo.toml`: drop the direct `earshot` dependency and re-export the detector
  through services; add the `voice-check` feature and the `echo_check` example.
- `src-tauri/examples/echo_check.rs`: the room check.

## Steps
1. Move `segmenter.rs` and `resample.rs` with their tests. Constant listening must behave the
   same: no constants change.
2. Write `SincResampler { new(from, to), push(&[f32], &mut Vec<f32>) }`: a streaming 32-tap
   Hann-windowed sinc, cut off at 7.2 kHz when going to 16 kHz. Linear resampling folds sound
   above 8 kHz back into the band, where the mic and the reference would no longer match.
   Constant listening keeps `StreamResampler`.
3. Write `EchoCanceller` over `sonora::AudioProcessing`:
   - `Config { echo_canceller: Some(EchoCanceller::default()), ..Default::default() }`, capture
     and render both `StreamConfig::new(16_000, 1)`, `.echo_detector(true)`.
   - `render(&mut self, samples: &[f32])` buffers to 160-sample frames and calls
     `process_render_f32`; `capture(&mut self, frame: &[f32; 160]) -> [f32; 160]` calls
     `process_capture_f32`. Since the work before phase 14 there are three behind it, and it returns
     `Cleaned`; see "Three cancellers" in phase 03. No call to `set_stream_delay_ms`: the built-in estimator found
     every delay tried.
   - `stats(&self) -> EchoStats { erle_db, delay_ms, residual_likelihood }` from `statistics()`.
4. Unit tests with a synthetic room (direct path plus 150 ms of decaying seeded noise) over
   generated speech-like bursts: at 40, 120 and 250 ms delay the far-end-only stretch after 3 s
   drops by at least 30 dB, and a near-end burst during playback keeps at least 50% of its
   energy.
5. `echo_check` (`required-features = ["voice-check"]`, so `cargo test` doesn't build it): `--wav
   <16-bit file> --out <dir> [--input <name>] [--output <name>] [--no-cancel]`. It plays the file on
   the output device, records the mic, runs the canceller, writes `mic.wav` and `clean.wav`, and
   prints echo level before and after, delay, ERLE, voiced frames, the longest run of voiced frames
   after the first 3 s, and the range of `residual_likelihood`. It says when to stay quiet (first
   half) and when to talk over it (second half), and reports each half.
6. Run it on Tim's desk speakers, and on `haruspex-mac` and `haruspex-win`. It passes when the
   quiet half has no run of 8 or more voiced frames and the talking half is at least 35% voiced.
7. If the quiet half fails on any device, set `noise_suppression` to
   `NoiseSuppressionLevel::Moderate` for every device and run all three again. If that takes a
   talking half under 35%, turn it off again. A device that still fails the quiet half is
   recorded in the PR, and phase 03's taking-turns mode covers it. One that fails only the
   talking half is recorded too, and phase 14's guide page says to use a headset with it.
8. Set `ECHO_LIKELY` in `echo.rs` to the midpoint between the talking half's median
   `residual_likelihood` on the best device and the quiet half's on the worst with the canceller
   off (`--no-cancel`). If the two overlap, use 0.5. Phase 03 measured it on the room
   recordings and doesn't use it: see its step 9.

## Build gate
From `src-tauri/`: `cargo fmt -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
`cargo test --workspace`, `cargo build --example echo_check --features voice-check`. From the
root: `node scripts/check-rust-cycles.mjs`. CI green on Linux, macOS and Windows.

## Test plan
- The moved segmenter and resampler tests pass unchanged.
- The synthetic-room tests from step 4.
- The room check from step 6, its numbers in the PR body. Step 6 needs Tim in the room.
- Constant listening still dictates and still pauses during read-aloud.

## Commit
`feat(voice): add an echo canceller and a room check for it`

## Rollback
Revert the commit. Nothing calls the canceller yet, and the moved modules go back to the app.
