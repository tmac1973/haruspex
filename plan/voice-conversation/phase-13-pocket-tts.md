# Phase 13 — Pocket TTS as the conversation voice

**Depends on:** 01, 03, 05, 08 · **Enables:** 14, 15

## Goal
Conversations speak with Kyutai's Pocket TTS: a preset voice, or a copy of one of your saved
voices. Kokoro stays for reading answers aloud and for audio files, and is the conversation's
fallback.

Measured on 2026-12-24 on a Ryzen 7 9800X3D, with nothing else running: first sound after
22–260 ms against Kokoro's 517–776 ms, 0.18 s of CPU per second of speech against 0.49 s, and
0.8 GB of memory against 2.8 GB. It runs from local files with no network, stops at once when the
request is dropped, and starts in 0.4 s. Copying a voice took 3 s, and the copy then works with the
preset-only model. One running server spoke two voices in turn, with first sound after 22–37 ms.

## Files touched
- `POCKET_TTS_VERSION`, `scripts/fetch-pocket-tts.sh`: new. `scripts/dev-setup.sh`,
  `scripts/ci-placeholder-sidecars.sh`, `scripts/ci-runner/agent/run-suite.sh` and `.ps1`,
  `.github/workflows/release.yml`, `.github/workflows/platforms.yml`, `src-tauri/tauri.conf.json`:
  the `haruspex-pocket-tts-{triple}` sidecar. `scripts/package-server.sh` packs whatever
  `tauri.conf.json` lists, so it needs no change.
- `src-tauri/crates/haruspex-services/src/pocket_tts.rs` and its tests: `PocketTts` (the server),
  `PocketLease` (one conversation's use of it), `VoiceFiles`, and voice copies.
- `src-tauri/crates/haruspex-services/src/tts.rs`: koko started again when it dies.
- `src-tauri/crates/haruspex-services/resources/pocket/english.yaml`: its config, as a template
  compiled in.
- `src-tauri/crates/haruspex-services/src/models.rs`: `POCKET_MODEL`, its tokenizer and voices.
- `src-tauri/crates/haruspex-services/src/voices.rs`: a copy's file beside its `reference.wav`.
- `src-tauri/crates/haruspex-services/src/voice/synth.rs`: `ConversationVoice`, the
  `Synthesize` that picks the engine, over phase 05's `KokoVoice`. `in_words.rs`: numbers as words.
  `text_pieces.rs`: long sentences cut into pieces it says whole.
- `src-tauri/src/pocket_tts.rs`, `src-tauri/src/voice_conversation/mod.rs`, `src-tauri/src/lib.rs`,
  `src-tauri/src/rpc_manifest.rs`: use it; commands `pocket_tts_status`,
  `pocket_tts_download { voice }`, `pocket_tts_cloning_model_add { path }`,
  `pocket_tts_voice_copy { id }`.
- `src-tauri/crates/haruspex-services/src/owner/host_rpc.rs` with the app's and the server's hosts:
  `pocket_tts()`, for a browser's `voice_delete`.
- `src/lib/stores/settings/types.ts`, `defaults.ts`, `sqliteSync.ts`, `personalKeys.ts`,
  `src-tauri/crates/haruspex-core/src/settings/{sections.rs,personal.rs}`: `conversationVoice`,
  each user's own as `ttsVoice` is.
- `src/lib/audio/pocketVoices.ts`, `src/lib/components/settings/ConversationVoiceSection.svelte`
  and test: the choice, and `conversationReadAll`.
- `src/lib/audio/conversation/desktopIo.ts`, `controller.svelte.ts` and tests: get the chosen voice
  ready, and `Stopped { Speech }`. `src-tauri/crates/haruspex-services/src/voice/events.rs`: that reason.
- `NOTICE.md`, `scripts/fetch-licence-texts.sh`, `scripts/build-licences.mjs`, `CLAUDE.md`:
  licences, credits, the sidecar and port 3002.
- Generated types.

## Steps
1. Sidecar: release `v4.0.1` of `kyutai-labs/pocket-tts`, whose files are named `3.3.0`. Pin both
   and the SHA-256 of all five archives. It is MIT. On x86-64 it is built for x86-64-v3, so it needs
   AVX2, FMA and BMI2: without them, Kokoro is used.
2. Files, downloaded on first use into `<models>/voice/pocket/`, all from
   `huggingface.co/kyutai/pocket-tts-without-voice-cloning` (CC BY 4.0) at pinned revisions:
   - `languages/english/model.safetensors` at `a7056f505a4a8ca72d8b5fb1440071d6f1a35739`,
     219 029 196 bytes, SHA-256 `4c56cbd171c63e8a26ea61f5d48b8a0cd8f3c51f4652c0ab9a19bfcced8c931d`;
   - `languages/english/tokenizer.json` at `00eac05ed3d16bdc3f6b5d598874019c34a89214`, 245 020
     bytes, SHA-256 `f498428e1eafee50492f7be13dc9bfafcfc12e508cd0eb1b01c92ecd5d8c6687`;
   - `languages/english/embeddings/<voice>.safetensors` at
     `a3055dcb533cf2ec90458008a01e7cef550bae2a`, only for the chosen voice, 5–8 MB each. Bill's and
     Caro's files are named `bill_boerst` and `caro_davy`.
3. Preset voices, only those whose recordings allow any use: Anna (the default), Alba, Azelma,
   Charles and Eponine (CC BY 4.0), Bill and Caro (CC0). Kyutai's other voices include
   non-commercial ones, such as Cosette and Jean. Credit Kyutai, Alba MacKenna, the VCTK
   corpus and LibriVox in `NOTICE.md`.
   Kyutai doesn't say who speaks, so the list describes each voice by its measured pitch: Alba, Bill
   and Charles low, Caro and Eponine medium, Anna and Azelma high.
4. `PocketTts`, on the shared sidecar lifecycle: `serve --host 127.0.0.1 --port 3002 --quantize
   --config <ours> --default-voice <file>`. Our config is upstream's with the three paths made
   local, so it never fetches a model. It starts with the first conversation and stops when the last
   one ends, so it uses no memory otherwise.
5. One server speaks every caller's voice. Each request names its voice with `voice_url`, which
   takes only web addresses, so `VoiceFiles` serves the voice files in use on 127.0.0.1, at a random
   port, under a random path. Each conversation's voice has a name of its own there. It was the file's
   SHA-256 until phase 15, but two conversations that began to speak in one voice at once then made
   the server fetch one file twice, and it answered both with an error. Pocket TTS keeps what it
   fetches under its home folder: give it one of ours, `<models>/voice/pocket/home`, made new at each
   start and deleted when it stops. A fixed place, so what a crash leaves there goes at the next
   start. `MALLOC_ARENA_MAX=2` (added in phase 14) keeps glibc from holding on to over 1 GB.
6. `stream(text, on)`: `POST /tts` as a form with `text` and `voice_url`; skip the 44-byte WAV
   header; 16-bit to `f32` at 24 kHz. Dropping the request stops the synthesis, which is how `hush`
   cancels it. It makes one sentence at a time, about 20 times faster than it is spoken, so two
   conversations share it without a gap.

   Before it speaks, `in_words` writes numbers, money, times, dates and percentages as words, and
   short words without a vowel (`npm`, `gcc`) as letters. Measured on 2026-12-26 with Nano writing down
   what it said: it misreads digits ("$1,299.99" as "$2099", "1,482 files" as "482 files"), and says
   the same numbers right as words. An approval's read-back must be right. Kokoro reads digits itself.

   `text_pieces` then cuts what is longer than 48 of its tokens, and each piece is a request of its
   own. Pocket TTS makes at most 50 tokens at once. It cuts longer text at commas, but a spelled-out
   command has none: it left words out, `rm` among them, and still answered 200. In pieces, five long
   commands lost no word in two takes each.
7. `ConversationVoice` speaks with Pocket TTS when that is chosen and can run, and otherwise with
   Kokoro in the user's `ttsVoice`. Phase 05's `start` now takes `conversationVoice` as its `voice`,
   and needs koko ready only when Kokoro is to speak.
   - No AVX2: known before any download. Kokoro speaks, with no toast, and the presets and saved
     voices are disabled with the reason in the `title`.
   - A download or start fails: Kokoro speaks, and one toast says why.
   - It dies in the middle: start it once more and make the failed sentence again. If that fails too,
     that sentence and the rest of the conversation go to Kokoro, and one toast says why.
   - A sentence that is made again starts from its beginning, after 200 ms of silence when part of it was
     heard; a long one from the beginning of the piece that failed. So `Spoken` always means that one
     voice said all of it.
   - Kokoro's own files are about 350 MB, which koko fetches the first time it starts. If that fails
     at the start, the conversation doesn't start. Kokoro is started once more too when it
     dies. Whenever neither can speak in the middle, the conversation ends with the new
     `Stopped { reason: Speech }` and the toast "Haruspex can't speak now.
     The answer is on screen."
8. Copying a voice needs Kyutai's other model, which they give only to people who accept their
   terms. Haruspex doesn't host it or ask for a Hugging Face login. **Get the file…** opens
   `huggingface.co/kyutai/pocket-tts`, and **Add file…** takes the downloaded
   `languages/english/model.safetensors`, checks its SHA-256
   (`bc96b82436c5ec00d3118ef3b01bc3358423e1766ecae3dca0aeea84789e7d74`) and keeps it as
   `cloning.safetensors` beside the others. It is over the limit for browser uploads, so **Add
   file…** shows only in the desktop app.
9. `pocket_tts_voice_copy { id }` runs `export-voice` with that model on the saved voice's
   `reference.wav` and writes `pocket.safetensors` beside it. A saved voice exists only with its
   owner's recorded consent, which covers the copy. Deleting the saved voice deletes the copy, also
   the one in the temporary folder. `voice_delete` refuses while a conversation speaks in it: "A
   conversation is using this voice. Turn it off first."
10. `pocket_tts_status` tells the page whether Pocket TTS can run here, whether the cloning model is
    there, and which saved voices have a copy. Settings → Audio → **Conversation voice**: the presets,
    the saved voices, and "Text-to-speech voice (Kokoro)". Choosing a saved voice
    copies it, or, without the cloning model, shows step 8's two buttons, and the copy starts by
    itself after **Add file…**. The setting changes only when the copy exists. In a browser whose
    host lacks the model, saved voices without a copy are disabled, with the reason in the `title`.
    The setting is `conversationVoice`: `pocket:<name>` (default `pocket:anna`), `saved:<id>` or
    `kokoro`. A saved voice that is gone, or that has no copy, counts as the default.
    Below it, a checkbox for phase 08's `conversationReadAll`: "Read whole replies aloud", with the
    `title` "Reads tables, lists and all of what you approve, for when you can't see the screen."
11. The section shows on the condition the **Conversation** menu item has, so it stays hidden
    until phase 14.
12. Settings → Audio now has four sections about voices, so a few words beside each heading say where
    it is used: **Voice** "Reading answers aloud", **Conversation voice** "Conversations from the mic
    menu", **Speech engine** "Audio files and video narration", **Saved voices** "For conversations,
    audio files and narration" (without conversations where there are none). They replace the longer
    lines in those sections.

## Build gate
All suites as in phase 08, `node scripts/check-sidecar-coverage.mjs`, `npm run build:licences`, and
the release workflow's packages on all three systems. The PR gets the `no-docs` label.

## Test plan
- Unit, with a fake server: the header is skipped however the bytes are split; dropping the
  request ends it; after one crash mid-reply every sentence is still heard, in the same voice; a
  refused start, a second crash and a CPU without AVX2 speak with Kokoro; a second crash with
  Kokoro's files missing gives `Stopped { Speech }`; a long command without a comma is asked for in
  pieces, and all of it is there.
- `VoiceFiles` serves only the voices in use, only under its random path, and only on loopback.
- The config template has no `hf://` or `http` path left in it.
- A wrong file given to **Add file…** is refused by its hash and not kept.
- Deleting a saved voice removes both copies, and the setting falls back to the default. Deleting one
  that is speaking is refused.
- "Read whole replies aloud" is reached and changed with the keyboard, and a screen reader says its name
  and state.
- With the network off: a conversation with a downloaded preset voice, and with a copied one.
- By hand on the desk speakers: phase 01's room check with a Pocket TTS clip, then a conversation
  with Anna and one with a copied voice. The median from end of speech to first sound, next to
  phase 08's.

## Commit
`feat(voice): speak conversations with Pocket TTS, in your own voice if you like`

## Rollback
Revert the commit. Conversations speak with Kokoro, and downloaded files do no harm.
