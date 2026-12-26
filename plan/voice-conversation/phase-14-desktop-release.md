# Phase 14 — Release it on the desktop

**Depends on:** every earlier phase · **Enables:** 15, 16

## Goal
Conversation mode, documented and tested on all three systems, shown to everyone in the desktop
app.

## Files touched
- `docs/guide/conversation.md`: new page. `src/lib/guide/guide.ts` puts it after `voice`;
  `src/lib/guide/pages.test.ts` and `site.test.ts` list and count it.
- `src/lib/agent/tools/_leanProfile.ts`: `haruspex_docs` names every page, so lean mode's budget for
  Lean + files grows by 100 characters.
- `docs/guide/voice.md`: replace "It doesn't … hold a spoken conversation" with a pointer.
- `docs/guide/shortcuts.md`, `src/lib/shortcuts.ts`: `Ctrl + Shift + F2`.
- `docs/guide/settings.md`: the Conversation voice section. `README.md`: the feature list.
- `docs/showcase/music-voice.md`: "Have a conversation" and "Approve a command by voice" cards.
- `src/lib/audio/conversation/controller.svelte.ts`, `src/lib/components/MicButton.svelte`,
  `src/lib/components/settings/AudioSection.svelte` and `SavedVoicesSection.svelte`,
  `src/routes/+layout.svelte`, the settings files from phase 08 (TypeScript and Rust): remove
  `voiceConversationPreview`. A value that is already stored is ignored.
- `plan/voice-conversation/`: record results.

## Steps
1. `conversation.md`, under 6 000 bytes, sections: turn it on; talk over it; what to say ("stop",
   "hold on", "I'm back", "read the rest"); have whole replies read (Settings → Audio → Conversation
   voice → Read whole replies aloud), and that code in a reply isn't read out; answer questions and
   approvals; what you hear while it works; when it takes turns; if it hears itself or cuts you off;
   choose or copy a voice (Settings → Audio → Conversation voice); what it doesn't do (commands in
   other languages, telling voices apart, other apps' sound, other computers' sessions, a browser).
   Say plainly that anyone in the room can approve an action, that Python code, a tool's details, an
   email's text and the end of a long command are only on screen unless whole replies are read, and
   that a headset helps when talking over it doesn't work.
2. Point to the new page from `voice.md`, `shortcuts.md` and `settings.md`. `speech.md`,
   `notebooks.md`, `chat.md`, `shell.md` and `troubleshooting.md` are full.
3. Run the hand tests below. The ones marked **must** are run, and any failure fixed, before the
   setting is removed. The others can move to issue 1939 when the hardware isn't at hand.
4. Remove the setting. The item then shows wherever `conversationIo()` gives one: the desktop.
5. Close the matching boxes of issue 1119 in the PR, and add any optional hand tests not run to
   issue 1939.

## Build gate
All suites: `cargo test --workspace`, clippy, fmt, `npm run check`, `lint`, `format:check`, `test`,
`npm run e2e:ui`, `node scripts/build-showcase.mjs`. The Guide check passes without a label.

## Test plan
Hand tests, results in the PR. Tim runs the ones that need a person in the room.
- **must** Desk speakers at normal volume: a one-minute reply plays to the end, and none of its
  words are sent.
- **must** The same with the webcam that failed phase 01's room check: at most five short pauses before
  it takes turns, and at most one stray phrase is sent.
- **must** At least 9 of 10 short things said over long replies in a normal voice ("stop", "no",
  "hold on"), with at least 6 s of speech between them, get through and leave it full duplex, on
  speakers and on headphones.
- **must** Talking over it silences it within 300 ms (from a recording), and the first word is kept. The
  canceller used to mute the first 60 to 270 ms; see "Three cancellers" in phase 03 for what was done.
- **must** Each room check again after at least 3 s of quiet: phase 01's start cold, and one microphone
  that passed them leaked after quiet, until phase 03 got its strict canceller.
- **must** Ten approvals and five questions with short options, on desk speakers at high volume
  with nobody speaking: nothing runs and nothing is answered.
- **must** On a laptop's own speakers: the one-minute reply again, and, when it stays full duplex, the
  short things and talking over it too.
- **must** Two "mm-hm"s and a cough within a minute let it carry on, and it stays full duplex.
- **must** With a Bluetooth speaker, ten questions with short options and nobody speaking: nothing is
  answered.
- **must** On desk speakers, ten answers ("two", "the second one", an option's name) said while the options
  are read: at least nine are taken as meant, and each is said back. If a question answered itself in this
  test or in the two with nobody speaking, an answer over the read-back gets "Say that once more." again.
- **must** With "Read whole replies aloud" on and the screen covered: "compare three laptops" is
  understood by ear alone, and so are a command, a Python script and an email before approving them.
  With it off, the voice stops where the table or list starts, and "read the rest" reads on.
- **must** A question with a 1 s pause is one message, for 9 of 10 tries.
- **must** The median from end of speech to first sound is under 2 s, thinking off.
- **must** Anna, a copied voice and "Text-to-speech voice (Kokoro)" each hold a conversation.
- **must** A ten-minute Code task with updates, one steering remark, one voice approval and "stop".
- **must** An hour left on: no growth in memory, and the mic closes when it is turned off.
- **must** Push-to-talk, constant listening and F3 as before.
- **must** `haruspex-mac` and `haruspex-win`: the installed build starts, asks for the mic and
  speaks.
- Talking and interrupting on the Mac and on Windows, with a person at the machine.
- Headphones and a Bluetooth speaker: full duplex or taking turns, never
  answering itself.

## Commit
`feat(voice): spoken conversation in every composer`

## Rollback
Revert this commit alone: the preview setting comes back, off by default, and the mode is hidden.
