# Phase 02 — Turn detector

**Depends on:** 01 · **Enables:** 03, 04, 05, 08, 15, 16

## Goal
A `TurnDetector` that hears the last 8 seconds of speech and says how likely it is that the
speaker has finished. It runs pipecat's Smart Turn v3.2 (BSD-2-Clause, 8.7 MB) in ONNX Runtime,
which the app already has for memory's embeddings.

This plan first chose tract, a pure Rust runtime, so that no ONNX Runtime ships. One already did.
Tim chose ONNX Runtime on 2026-12-24, after both had run on the same 16 clips: the verdicts were
the same, a check took 19 ms on one core instead of 95, and tract would have added 28 more crates.

On 40 clips of four sentences, made with VoxCPM2, it judged 16 of 20 finished ones and 18 of 20
unfinished ones correctly after 200 ms of quiet. After 600 ms, when phase 03 asks again, it was 18
and 18. Scores near the middle move by 0.2 when the features change by 0.00001 (by more in
tract), so a score means little beyond which side of 0.5 it is on.

## Files touched
- `src-tauri/crates/haruspex-services/Cargo.toml`: `ort`, at the version `fastembed` asks for, and
  `rustfft = "6.4"`.
- `src-tauri/crates/haruspex-services/src/onnx.rs`: ONNX Runtime's setup, one per process.
- `src-tauri/crates/haruspex-services/src/memory/embedder.rs`: uses that setup.
- `src-tauri/crates/haruspex-services/src/voice/mel.rs`: Whisper log-mel features.
- `src-tauri/crates/haruspex-services/src/voice/turn.rs`: `TurnDetector`.
- `src-tauri/crates/haruspex-services/src/models.rs`: `TURN_MODEL` download, path and tests.
- `src-tauri/src/models.rs`, `src-tauri/src/lib.rs`, `src-tauri/src/rpc_manifest.rs`:
  `voice_turn_model_path` and `voice_turn_model_download`.
- `src-tauri/crates/haruspex-services/tests/fixtures/voice/`: four short 16 kHz mono WAVs.
- `NOTICE.md`: the model's licence.
- Generated files from `./scripts/export-ipc-types.sh`.

## Steps
1. `mel.rs`: 16 kHz input; keep the last 128 000 samples and pad the front with zeros; scale the
   waveform to zero mean and unit variance; reflect-pad 200 each side; periodic Hann window of
   400, hop 160, FFT 400; 80 Slaney-scale, Slaney-normalised mel bands over 0–8000 Hz; `log10`
   with a floor of 1e-10; clamp to `max - 8`; `(x + 4) / 4`. Output is 80 × 800.
2. `onnx.rs`: `environment()`, made once. ONNX Runtime allows one per process, and `fastembed` refuses
   to load when someone else made it, so memory's embedder gets it through `with_environment`.
   `turn.rs`: a session with one thread behind a mutex. The output is a probability already:
   `finished(&self, audio: &[f32]) -> Result<f32, String>`. `FINISHED = 0.5`.
3. Define `trait TurnJudge: Send + Sync { fn finished(&self, audio: &[f32]) -> Result<f32, String>; }`
   and implement it, so phase 03 can test with a fake.
4. Download like `WHISPER_VAD`: file `smart-turn-v3.2-cpu.onnx`, 8 679 182 bytes, SHA-256
   `2bb026316b14a660486a75b1733cd3fbab8c2fd0314dc9af7be49f8cca967e4f`, from
   `huggingface.co/pipecat-ai/smart-turn-v3` at a pinned revision, into `<models>/voice/`.
   Labels "Downloading the turn detector" and "Verifying the turn detector".
5. Fixtures: "What time is it in Tokyo?", "No, use the other file.", "Send an email to my
   landlord saying that…" and "So the thing I'm trying to do is…", made with
   `ggml-org-VoxCPM2.Q8_0` on compute2, cut to 16 kHz mono with 200 ms of quiet at the end.
6. Licences: `scripts/crate-licences.mjs` collects the new crates' texts at build time; run
   `npm run build:licences` and check that sonora, ort and rustfft are listed. Add a "Turn
   detector" section to `NOTICE.md` that names Smart Turn v3.2 and its BSD-2-Clause licence.

## Build gate
As phase 01, plus `./scripts/export-ipc-types.sh` with no drift. Record the release build time
and binary size before and after in the PR, since the app crate's release build is already heavy.

## Test plan
- Mel: a 1 kHz tone peaks in the band that holds 1 kHz; silence and 20 s of input both give a
  finite 80 × 800 result; only the last 8 s of long input matter.
- An `#[ignore]` test runs the real model from `HARUSPEX_TURN_MODEL` on the four fixtures:
  finished ones at least 0.5, unfinished ones under 0.5. Run it locally, together with memory's
  `embeds_paraphrases_closer_than_unrelated_text`, and paste the output.
- The download constants are covered by the existing pinned-URL tests in `models.rs`.

## Commit
`feat(voice): add a detector for the end of a spoken turn`

## Rollback
Revert the commit. A downloaded model file stays in the models folder and does no harm.
