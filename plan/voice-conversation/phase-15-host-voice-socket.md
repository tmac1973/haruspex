# Phase 15 — Conversation over the web API

**Depends on:** 02, 03, 04, 13, 14 · **Enables:** 16

## Goal
A WebSocket on the owner API that carries a browser's microphone to the engine and speech back,
in the desktop app's Remote control and in haruspex-server.

## Files touched
- `src-tauri/crates/haruspex-core/Cargo.toml`: axum's `ws` feature.
- `src-tauri/crates/haruspex-core/src/http_api/voice.rs`: route, frames, limits, `VoiceHost` trait.
- `src-tauri/crates/haruspex-core/src/http_api/{mod.rs,routes.rs}`: `/api/v1/voice`, state field.
- `src-tauri/crates/haruspex-services/src/owner/voice.rs`: `EngineVoice`, the engine behind it.
- `src-tauri/src/owner/mod.rs`, `src-tauri/crates/haruspex-server/src/host.rs`: provide it.
- `docs/guide/remote-control-api-voice.md`: the endpoint, on a page of its own, since
  `remote-control-api.md` has no room left for a protocol; `src/lib/guide/guide.ts` lists it.
  `docs/server.md`: where an administrator puts Kyutai's cloning model,
  `<models>/voice/pocket/cloning.safetensors`, since it is over the limit for browser uploads, and
  what nginx needs to pass a WebSocket on.
- `src-tauri/crates/haruspex-services/src/owner/host_rpc.rs`: phase 13's `pocket_tts_download` and
  `pocket_tts_voice_copy` for a browser, under `HostRpcAccess::Drive` and the caller's own voices,
  and `pocket_tts_status` under `Read`, which the voice picker in Settings → Audio asks first.

## Steps
1. `GET /api/v1/voice` upgrades after `authenticate_request_opts(headers, ip, false)`, as
   `/api/v1/events` does, since a browser can't add the CSRF header to a WebSocket. `cross_site`
   already refuses another site's page. A page can't read why an upgrade was refused, so
   `GET /api/v1/voice/ready` makes the same checks as an ordinary request and answers with
   `{ ready, reason }`. It needs `Role::can_drive()`, the scope
   `voice_transcribe_upload` has. Guests get 403.
2. Binary up: 16 kHz mono 16-bit little-endian, 20 ms a frame. Binary down: a 4-byte little-endian
   utterance id, then 24 kHz mono 16-bit. Text both ways is JSON: `start { takeTurns }`, `say {
   id, text }`, `hush`, `resume`, `hold { on }`, `played { id, done }`, `silent { latencyMs }` up; phase 03's
   `ConversationEvent` and `output { action: pause | resume | clear | end, id }` down.
3. `VoiceHost` is a trait beside `Speech`, with a `NoVoice` default that has no speech. It gives a
   pair of channels, so core knows nothing about audio.
4. `EngineVoice` runs the engine with `EchoMode::Upstream` and the `start` message's `takeTurns`.
   `Transcribe` is phase 05's `ConversationSpeech`. It holds one `SpeechToText::lease` for the whole
   conversation, so the model isn't loaded per phrase, and its `tell` sends a `Notice`. `Synthesize`
   is phase 13's `ConversationVoice`, over the host's one `PocketServer` and `KokoServer`. The
   speech model is the host's Settings → Audio → Speech model; the spoken language,
   `conversationVoice` and `ttsVoice` are the caller's own. Models download on `start`, with
   progress on the event bus as elsewhere, for one conversation at a time. When whisper is what
   hears it, that is voice input's own (`Mic::Here`), not the video tools' as for a browser's
   push-to-talk: only that one has a speech detector, and the video tools would wait for theirs
   until the conversation is over.
5. `Speaking` and `Spoken` come from the browser's `played` messages, since only it knows what has
   sounded: one that isn't `done` becomes phase 03's `RoomAudio::playing`, and one that is becomes
   `RoomAudio::played`. The browser sends `done: true` only when an id has played to its end, which
   it can tell only once the host has said that nothing more comes of that id (`SpeechOutput::end`),
   so `output` gets an action `end { id }`. The engine knows what it has paused or cleared. `played`
   for a cleared id is ignored. The page sends `silent` among its mic frames when its speech has
   gone quiet, after a pause, a `clear` or the end of what was sent, and the host passes it on as
   phase 03's `speech_stopped`. A `played` that isn't `done` withdraws it, so an old one never
   counts for later speech. The page sends one when an id starts, and again when it goes on after a
   pause. If neither a `silent` nor a `played` that isn't `done` has come within 2 s of a `done`, a
   `pause` or a `clear`, the host counts speech as ended then; after a `done`, only when nothing
   else is left to play. Audio that was sent and isn't yet `done` counts as left to play, so a
   barge-in pauses it even before the first `played`, and `interrupted` and taking turns count from
   when it is sent.
6. Limits: one conversation per signed-in session (a new one replaces the old), 4 on a host, 64 KB a
   message, ping every 20 s and close after two misses, and when 5 s of audio is unsent, begin no
   sentence until some has gone. One that has begun is made to its end: Pocket TTS makes one at a
   time for everybody, so to stop taking from one would keep the other conversations silent, and
   after 10 s it would count as hung and be started again. When audio is waiting and none of it has
   gone for 10 s, close without a code, so the page tries again. Send a small `alive` message every
   20 s, because a page can't see pings. A page can't read the status of a refused upgrade, so these
   accept it, send an `Error` with a sentence, and close with a code: 4001 replaced, 4002 host full,
   4003 no speech here, 4004 access ended, 4005 server stopping, 4006 couldn't start: the
   speech-to-text or turn model couldn't be fetched or started, or neither voice could. Pocket TTS
   failing alone sends a `Notice`, as it does on the desktop, and goes on with Kokoro.
7. Access revoked (`AccessWatch`) or signed out closes it with 4004, and a stopping server with
   4005, when event streams end too.
8. Log starts, stops and errors only. Never log transcripts or keep audio.

## Build gate
From `src-tauri/`: fmt, clippy, `cargo test --workspace`; `./scripts/export-ipc-types.sh`;
`node scripts/check-rust-cycles.mjs`; the server image and tarball workflows build.

## Test plan
- `/api/v1/voice/ready` gives the reason for a signed-out page, a read-only device, a guest and a
  host without speech.
- Integration, with a fake `VoiceHost`: no credential 401, a guest 403, another origin 403, a
  read-only device 403, an owner upgrades, and a fifth conversation gets an `Error` and 4002.
- Two server users at once hear only their own events and audio.
- Revoking a device closes its socket with 4004, and a second page's start closes the first with 4001.
- A failed speech-to-text download gives an `Error` with the reason and 4006. A failed Pocket TTS
  download gives a `Notice`, and the conversation goes on.
- Ten minutes with nobody talking, and a hold as long, leave the socket open.
- A short leak in the second of two sentences, with a gap between them, isn't judged by the first one's
  `silent`.
- A leak, a `resume`, and a second leak in the same sentence: both are judged.
- Two sentences without a gap, the second 6 s long: a leak in its fifth second is judged.
- A page that never sends `silent` is still heard 2 s after its speech has ended, also when taking
  turns.
- A quiet leak that ends with `silent` gives `Dismissed { own: true }`, also when `silent` comes 300 ms
  after the pause was sent.
- After `clear`, a late `played` with `done: true` gives no `Spoken`, and a session that is taking
  turns hears the user again.
- Two users with different voices each hear their own.
- With the real engine: phase 02's fixtures streamed in give the right utterances, and `say`
  returns audio.

## Commit
`feat(server): carry spoken conversations over the web API`

## Rollback
Revert the commit. The desktop's conversation doesn't use the route.
