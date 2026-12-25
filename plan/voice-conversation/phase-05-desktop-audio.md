# Phase 05 — Desktop audio and commands

**Depends on:** 01, 02, 03, 04 · **Enables:** 08, 10, 13

## Goal
Run the engine on this computer's microphone and speakers, with Tauri commands to drive it and
events to follow it.

## Files touched
- `src-tauri/src/voice_conversation/mod.rs`: state, commands, event forwarding.
- `src-tauri/src/voice_conversation/output.rs`: `DeviceOutput`, the speaker side.
- `src-tauri/src/audio.rs`: `MicUser::Conversation`; make the output-device lookup shared.
- `src-tauri/src/tts.rs`: use the shared lookup in `play_queued`.
- `src-tauri/src/lib.rs`, `src-tauri/src/rpc_manifest.rs`: manage the state, register commands.
- `src/lib/ipc/commands.ts`, `src/lib/ipc/rpc.ts`, `src/lib/ipc/gen/*`: generated.
- `src/lib/e2e/installMocks.ts`: answers for the new commands.

## Steps
1. `DeviceOutput` opens one rodio sink for the whole conversation and plays one endless `Source`
   at 24 kHz mono. The source returns queued samples, or zeros when paused or empty, so the
   stream never stops and the reference never has a gap.
2. As samples are pulled, the source collects blocks of 240 and hands them to the engine with
   `try_send` on a bounded channel. Those are the echo reference, zeros included, resampled from
   24 to 16 kHz. The audio callback never waits: a full channel drops the block and counts it.
3. `pause()` and `clear()` fade out over 10 ms to avoid a click. Among its blocks, and in order with
   them, the source calls phase 03's `RoomAudio::playing(id)` at an id's first sample and at its first
   after a pause, and `played(id)` after the last one, once `end(id)` has come. The engine works out
   what is audible from those. The blocks go to `RoomAudio::speakers`, which never waits and does its own
   dropping and counting, so step 2 needs no channel of its own.
4. Commands, all typed: `voice_conversation_start { deviceName, outputDevice, voice, speechModel, speechLanguage, turnModelPath } -> u32`,
   `voice_conversation_stop`, `voice_conversation_say { id, text }`, `voice_conversation_hush`,
   `voice_conversation_resume`, `voice_conversation_hold { hold }`. Events go out on
   `voice://conversation`.
5. `start` refuses unless speech to text and koko are ready, takes `MicLock` as `Conversation`
   ("The microphone is in use by a conversation"), and opens the mic with `open_input_stream`.
   `Transcribe` is phase 04's
   `SpeechToText`, leased until the conversation ends; `Synthesize` is `KokoServer::stream` at speed 1,
   until phase 13 adds Pocket TTS. A
   refusal is an `Err` with a sentence the page shows as it is. A change of voice, speech model or
   language applies from the next conversation.
6. `voice_conversation_hold` is the engine's `Page` hold. `TtsEngine::is_playing()` drives the
   separate `ReadAloud` one, since F3 plays outside the reference.
7. A lost mic or output device ends the session with `Stopped { reason: Device }`. Stop when the
   window that started it closes, so the mic is never left open with nobody listening.
8. Name the window in `start` through Tauri's `Window` argument and send events only to it.

## Build gate
As phase 03, plus `npm run check`, `npm run lint`, `npm run test`.

## Test plan
- Unit: the endless source gives zeros when empty, pauses without losing samples, clears, and
  reports the same samples to the reference that it plays.
- Unit: `MicLock` refuses push-to-talk and constant listening during a conversation, and the
  reverse, each with its own message.
- By hand in a dev build, from the devtools console: start, `say` two sentences, talk over the
  first, see `UserSpeaking` then `Utterance`; stop, and the OS mic indicator goes out.

## Commit
`feat(voice): run conversations on the desktop's microphone and speakers`

## Rollback
Revert the commit. No interface uses the commands yet.
