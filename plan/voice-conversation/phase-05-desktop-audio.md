# Phase 05 — Desktop audio and commands

**Depends on:** 01, 02, 03, 04 · **Enables:** 08, 10, 13

## Goal
Run the engine on this computer's microphone and speakers, with Tauri commands to drive it and
events to follow it.

## Files touched
- `src-tauri/src/voice_conversation/mod.rs`: state, commands, event forwarding.
- `src-tauri/src/voice_conversation/output.rs`: `DeviceOutput`, the speaker side.
- `src-tauri/src/audio_line.rs`: whether a device still works.
- `src-tauri/src/audio.rs`: `MicUser::Conversation`; `Microphone`, found first and opened later; make
  the output-device lookup shared.
- `src-tauri/crates/haruspex-services/src/stt.rs`: `ConversationSpeech`, a lease as the engine's
  `Transcribe`.
- `src-tauri/crates/haruspex-services/src/voice/synth.rs`: `KokoVoice`, koko as its `Synthesize`.
- `src-tauri/crates/haruspex-services/src/voice/events.rs`: `Notice`.
- `src-tauri/src/tts.rs`: use the shared lookup in `play_queued`.
- `src-tauri/src/lib.rs`, `src-tauri/src/rpc_manifest.rs`: manage the state, register commands.
- `src/lib/ipc/commands.ts`, `src/lib/ipc/rpc.ts`, `src/lib/ipc/gen/*`: generated.
- `src/lib/e2e/installMocks.ts`: answers for the new commands.

## Steps
1. `DeviceOutput` opens one rodio sink for the whole conversation and plays one endless `Source`
   at 24 kHz mono. The source returns queued samples, or zeros when paused or empty, so the
   stream never stops and the reference never has a gap.
2. The source makes its samples in blocks of 240 and hands each block to `RoomAudio::speakers`. Those
   are the echo reference, zeros included; the engine resamples them from 24 to 16 kHz.
   `RoomAudio::speakers` never waits and does its own dropping and counting, so the audio callback
   needs no channel of its own.
3. `pause()` and `clear()` fade out over 10 ms to avoid a click, and speech that goes on fades in. The
   samples of a fade stay in the sentence, so a pause loses none. Among its blocks, and in order with
   them, the source calls phase 03's `RoomAudio::playing(id)` at an id's first sample and at its first
   after a pause, and `played(id)` after the last one, once `end(id)` has come. The engine works out
   what is audible from those.
4. Commands, all typed: `voice_conversation_start { deviceName, outputDevice, voice, speechModel, speechLanguage, turnModelPath } -> u32`,
   `voice_conversation_stop`, `voice_conversation_say { id, text }`, `voice_conversation_hush`,
   `voice_conversation_resume`, `voice_conversation_hold { hold }`. Events go out on
   `voice://conversation`.
5. `start` takes `MicLock` as `Conversation` ("The microphone is in use by a conversation"), refuses
   unless koko is ready, and leases phase 04's `SpeechToText` until the conversation ends. It finds the
   mic with `Microphone::find`, since `room_audio` needs its rate, then opens the speakers and the mic
   and starts the engine. `Transcribe` is `ConversationSpeech`, which reports with the event
   `Notice { message }` when whisper takes over from Nano in the middle. A notice from the start is not
   repeated, since getting speech ready gave it to the page. `Synthesize` is `KokoServer::stream` at
   speed 1, until phase 13 adds Pocket TTS. A refusal is an `Err` with a sentence the page shows as it
   is. A change of voice, speech model or language applies from the next conversation.
6. `voice_conversation_hold` is the engine's `Page` hold. `TtsEngine::is_playing()` drives the
   separate `ReadAloud` one, since F3 plays outside the reference.
7. A lost mic or output device ends the session with `Stopped { reason: Device }`. A device is lost
   when its stream ends or has to be opened again (`StreamInvalidated`), after 10 errors with no sound
   between them, or when no sound passes for 5 s, silence included. The last two are for PipeWire:
   when it stops, cpal repeats one unnamed error some 90,000 times a second, and when the only
   speakers go, it says nothing. Two cases don't end it, because the system hides them: PipeWire moves
   the sound to another output when there is one, and in place of the only mic it gives silence, like
   a muted mic, until the next one comes.
   An underrun or overrun (`ErrorKind::Xrun`) of either goes to the engine as `broke_off`. Changing tabs
   in the app is enough to cause one on a busy computer.
   Stop when the window that started it closes or its page reloads, also while it is still starting,
   so the mic is never left open with nobody listening.
8. Name the window in `start` through Tauri's `Window` argument and send events to it. Every command
   acts only on the conversation of the window that calls it. Tauri also gives an event for one window
   to a plain `listen` in the others, so a page has to compare `session`. `Started` can come before
   `start` returns that id.

## Build gate
As phase 03, plus `npm run check`, `npm run lint`, `npm run test`.

## Test plan
- Unit: the endless source gives zeros when empty, pauses without losing samples, clears, and
  reports the same samples to the reference that it plays.
- Unit: a device that says it is gone is lost at once, errors with sound between them are lived with,
  and one that falls silent is lost after 5 s.
- Unit: `MicLock` refuses push-to-talk and constant listening during a conversation, and the
  reverse, each with its own message.
- By hand in a dev build, from the devtools console: start, `say` two sentences, talk over the
  first, see `UserSpeaking` then `Utterance`; stop, and the OS mic indicator goes out.
- The same without a person: a private PipeWire with virtual devices, `/dev/snd` hidden, and the clips
  in `tests/fixtures/voice/` played into the virtual mic. `XDG_STATE_HOME` has to be private too, or
  WirePlumber writes the user's saved defaults.

## Commit
`feat(voice): run conversations on the desktop's microphone and speakers`

## Rollback
Revert the commit. No interface uses the commands yet.
