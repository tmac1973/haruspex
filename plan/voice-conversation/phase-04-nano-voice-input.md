# Phase 04 — Cohere's Nano for voice input

**Depends on:** 01, 02 · **Enables:** 05, 08, 14, 15

## Goal
Push-to-talk and constant listening hear with Cohere Transcribe 2 Nano, and conversations will too.
Whisper stays for the video tools, which need the time of each word, and as the choice for
languages Nano doesn't know. This is useful by itself and changes nothing else about voice input.

Measured on 2026-12-24 with 96 clips of computer voices with known text. Wrong words, clean / in
noise / with others talking: Nano 2.1 / 2.1 / 3.5%, large-v3-turbo 2.3 / 1.9 / 4.8%, base.en
3.3 / 5.5 / 13.6%. On the processor alone, a sentence took Nano 102 ms on 8 cores, 188 ms on 4 and
266 ms on 2, with 0.8 GB of memory. Three limits shape this phase: it refuses audio over about
30 s, it makes up words for total silence, and when it guesses the language a short "No." came back
as "Não.".

## Files touched
- `src-tauri/crates/haruspex-services/src/stt.rs`: `SpeechToText`, `NanoServer`; `stt_tests.rs`.
- `src-tauri/crates/haruspex-services/src/voice/pieces.rs`: `has_voice`, `split_at_pauses`.
- `src-tauri/crates/haruspex-services/src/models.rs`: `NANO_MODEL` and `NANO_MMPROJ`.
- `src-tauri/crates/haruspex-services/src/sidecar_util.rs`, `src/lib/ports.ts`,
  `scripts/check-constants.mjs`: port 8769.
- `src-tauri/crates/haruspex-services/src/dictation.rs`, `owner/host_rpc.rs`: a browser's
  push-to-talk.
- `src-tauri/crates/haruspex-services/src/video/{transcribe.rs,ops.rs}`, `camera/watcher.rs`,
  `voices.rs`, `src-tauri/src/camera/commands.rs`: fetch base.en when no whisper model is there.
- `src-tauri/src/stt.rs`: commands `speech_to_text_ready { model, language }`,
  `speech_to_text_transcribe`, `speech_to_text_logs` and `speech_to_text_clear_logs`.
  `src-tauri/src/voice_listen/mod.rs`, `src-tauri/src/lib.rs`, `src-tauri/src/rpc_manifest.rs`.
- `src-tauri/crates/haruspex-server/src/{host.rs,main.rs}`: hold one `SpeechToText`, and stop it.
- `src/lib/audio/voiceCapture.svelte.ts` and test: `ensureSpeechReady` replaces
  `ensureWhisperReady`.
- `src/lib/stores/settings/{types.ts,defaults.ts,loader.ts,sqliteSync.ts}`,
  `personalKeys.ts`, `src-tauri/crates/haruspex-core/src/settings/{sections.rs,personal.rs}`: the
  settings. `src/lib/audio/speechChoice.ts`: the models and languages offered.
- `src/lib/audio/browserMic.ts` and test: a browser's push-to-talk names the model and the language.
- `src/lib/components/settings/AudioSection.svelte`, `VideoEditingSection.svelte`,
  `SettingsPanel.svelte` (Audio opens to a server user who isn't an admin, for the spoken language),
  `src/lib/components/LogViewer.svelte` and tests.
- `scripts/dev-setup.sh`: fetch Nano beside base.en.
- `NOTICE.md`, `README.md`, `CLAUDE.md`, `docs/server.md`; `docs/guide/voice.md`, `settings.md`,
  `video-speech.md`, `troubleshooting.md` and `server-users.md`; a card in
  `docs/showcase/music-voice.md`.
- Generated types.

## Steps
1. Before writing any code, Tim reads the 12 commands and 12 sentences below into an ordinary mic,
   and Nano and large-v3-turbo both write them down. Go on when Nano has no more wrong words than
   large-v3-turbo. Otherwise stop: this phase isn't merged, voice input keeps whisper, and in the
   later phases `SpeechToText` means today's `WhisperServer`.
   **Passed on 2026-12-25**: of 166 words Nano had 2 wrong and large-v3-turbo 3. Both wrote all 12
   commands down right. The median line took Nano 78 ms and large-v3-turbo 114 ms.
2. Files, downloaded on first use into `<models>/speech/cohere-nano/`, from
   `huggingface.co/ggml-org/cohere-transcribe-2.0-nano-GGUF` (Apache 2.0) at revision
   `b136349f147af4160b079e667e00601eda37a4a8`:
   - `cohere-transcribe-2.0-nano-Q8_0.gguf`, 89 564 544 bytes, SHA-256
     `f74c2d3aad7fd4d21a35d4f073c52f773174f23f08e45714310defbc5ca711b7`;
   - `mmproj-cohere-transcribe-2.0-nano-Q8_0.gguf`, 383 457 888 bytes, SHA-256
     `8d63b09ac86cea21f190e35a3e7dabd0a1357499590fa9c7984c6e72c51ef90c`.
3. `NanoServer` runs the bundled llama-server on the shared sidecar lifecycle, apart from the chat
   model's `LlamaServer`, whose settings and restarts don't concern it: `--host 127.0.0.1 --port 8769
   --device none -t <half the physical cores, at most 3> -c 2048 --parallel 1`, with the chat server's key and
   origin rules. It never uses the GPU: it is fast enough without, and the chat model keeps that
   memory. It took 8 threads until phase 14 was near: on a busy computer they wait for each other, and
   a phrase that takes 0.3 s with 3 took over 9 s.
4. `SpeechToText::lease(model, language)` starts the right server and gives a handle with
   `transcribe(wav)`. Nano starts in under a second and stops 5 minutes after its last lease, as the
   video tools' whisper does. Constant listening holds a lease while it is on. Push-to-talk takes one
   when the key goes down. `large-v3-turbo` uses the whisper servers used today: port 8766 for this
   computer's mic, 8768 for a browser's recording. The one on 8766 now stops 5 minutes after its last
   lease too, which gives the graphics card its memory back.
5. `has_voice` runs earshot over the audio. Under 10 voiced frames (160 ms) is "", and Nano isn't
   asked, so silence never becomes words. Whisper keeps its own detector.
6. `split_at_pauses` cuts audio over 28 s at the longest pause between 15 s and 28 s, or, with none,
   at the quietest frame of the last 2 s. The pieces are written down in order and joined.
7. Ask with `POST /v1/chat/completions`: the WAV as `input_audio`, `temperature: 0`, and the system
   message `<|verbatim|><|en|>` with the language, unless it is to be detected. That is what
   `/v1/audio/transcriptions` sends underneath, and unlike it, it can give `logprobs`: up to 9 tokens
   that are less than 8 times as likely as "no words" are "", since Nano writes "Yeah." and "Thank
   you." for coughs. "No words" is an end, or a blank and then an end. Chinese and Japanese phrases
   begin with that blank too, so there the token after it decides. `speechLanguage` goes only to Nano. A chosen large-v3-turbo
   is asked with `language=auto`. Today only a browser's recording is: the desktop names no language, so
   whisper-server assumes English, and a French sentence comes back as wrong English.
8. Settings → Audio → **Speech model** offers "Cohere Nano (14 languages)" and "Whisper large-v3-turbo
   (about 99 languages)". `speechModel` is `nano` (default) or `large-v3-turbo`, and a stored
   `base.en`, the old default, reads as `nano`. With Nano, **Spoken language** shows below it:
   English (default), Arabic, Chinese, Dutch, French, German, Greek, Italian, Japanese, Korean, Polish,
   Portuguese, Spanish, Vietnamese, or "Detect", with the `title` "Naming the language helps with short
   phrases." It is `speechLanguage`, each user's own on a server. `speechModel` stays the host's.
9. If Nano can't be downloaded or started, use a whisper model that is already on disk, and say so in
   one toast: large-v3-turbo first, then base.en, but that only when the spoken language is English or
   "Detect". With none, fail as today. If Nano dies while leased, start it once more and send the same
   audio again; if that fails too, do the same for the rest of the lease. While whisper stands in, Nano
   is tried again only after 10 minutes, so each phrase doesn't wait for a download that fails.
10. New installs no longer get base.en from voice input. When the video tools, camera alerts or saved
    voices find no whisper model, they fetch base.en themselves (148 MB), with the usual progress,
    instead of pointing to Settings → Audio. "whisper base.en (voice input’s)" becomes "whisper base.en".
11. The log viewer's **Whisper** tab becomes **Speech** and shows the server voice input uses.
12. Guide: the two models and the language in `voice.md` and `settings.md`; where base.en comes from in
    `video-speech.md`; the tab's name in `troubleshooting.md`, which is 2 bytes from its limit, and
    "Speech" is shorter.

The lines for step 1. Commands: Stop. · Approve. · No. · Hold on. · I'm back. · Yes, do it. · Cancel
that. · Keep both. · Say that again. · Wrap up. · Overwrite it. · Don't.

Sentences:
- The meeting is at half past three on Thursday the fourteenth of March.
- Run the unit tests in the haruspex folder and tell me what fails.
- Open the settings file and change the port from eighty to ninety.
- Can you search for flights from Halifax to Toronto on the twelfth of June?
- The function returns null when the list is empty, so the page never loads.
- Rename the branch to fix chat stores, then push it to GitHub.
- Write an email to Priya and ask whether the invoice was paid.
- Use Postgres instead of SQLite, and keep the old migrations.
- What did I say about the Vulkan driver in yesterday's notes?
- Actually, just Saturday. I don't need the whole weekend.
- Add a retry with a five second timeout to the download script.
- Make the button blue and move it next to the search box.

## Build gate
All suites: `cargo test --workspace`, clippy, fmt, `npm run check`, `lint`, `format:check`, `test`,
`npm run e2e:ui`, `./scripts/export-ipc-types.sh` with no drift, `node scripts/check-constants.mjs`.
The Guide check passes without a label.

## Test plan
- Unit: silence and noise give "" without a request; a 150 s recording is split into pieces under
  28 s whose text joins in order; `language` is left out only for "Detect"; `base.en` reads as `nano`;
  with no download possible, whisper on disk is used and one toast shows, but not base.en for French;
  after one crash the phrase in flight still arrives; large-v3-turbo is always asked to detect the language.
- With the real model: phase 02's "What time is it in Tokyo?" and "No, use the other file." come back
  right, and a two-minute recording loses no sentence at a cut.
- The server stops 5 minutes after the last lease, and stays while constant listening is on.
- A video transcription on a machine with only Nano fetches base.en and gives word times.
- Two users of haruspex-server with different languages each get their own.
- By hand: push-to-talk, constant listening with "send it", and a browser's push-to-talk, on Linux, the
  Mac and Windows; and with the chat model loaded, its GPU memory is the same as before.

## Commit
`feat(voice): hear with Cohere's Nano, and keep whisper for video and other languages`

## Rollback
Revert the commit. Older code reads any speech model but large-v3-turbo as base.en, so a stored `nano`
does no harm, and downloaded files stay unused.
