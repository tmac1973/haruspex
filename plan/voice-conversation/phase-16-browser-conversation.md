# Phase 16 — Conversation in a browser

**Depends on:** 02, 08, 10, 11, 12, 14, 15 · **Enables:** nothing further

## Goal
The same **Conversation** item on Remote control and haruspex-server, on a desktop browser and on
a phone.

## Files touched
- `src/lib/audio/conversation/browserIo.ts` and test: `ConversationIo` over the socket.
- `src/lib/audio/conversation/browserSound.ts`: the page's microphone, speakers and `AudioContext`.
- `src/lib/audio/conversation/voiceWorklet.js` and test: one processor for capture and playback, in
  plain JavaScript. Two would post through two ports, which have no order between them, and step 2
  needs one.
- `src/lib/audio/conversation/showingDownload.ts`: what `desktopIo.ts` did for a model's download,
  now for both.
- `src/lib/audio/conversation/io.ts`: pick the browser's when not in Tauri.
- `src/lib/audio/conversation/controller.svelte.ts` and test: the email remark, and an open prompt
  after a reconnect.
- `src/lib/components/MicButton.svelte` and test, `src/lib/utils/touch.ts`: the menu on touch screens.
  `ChatView.svelte`: room for the arrow among the chat's small buttons.
- `src/lib/e2e/`, `e2e/ui/fixtures.ts`, `src/routes/+layout.svelte`: a page that runs as a browser.
  `e2e/ui/conversation-browser.spec.ts`: a fake socket and a spoken exchange. It is a file of its own,
  because the fake microphone is an option of the whole browser.
- `docs/guide/conversation.md`, `docs/guide/voice.md` ("Talk from a browser") and the showcase card.
  `remote-control.md` and `server-users.md` are full, and need no change.

## Steps
1. Ask for the mic with `echoCancellation`, `noiseSuppression` and `autoGainControl` on and one
   channel. If `track.getSettings().echoCancellation` isn't true, tell the engine to take turns
   from the start with `start { takeTurns: true }`.
2. The worklet resamples the mic to 16 kHz and posts 20 ms frames. It also plays 24 kHz audio by
   utterance id, with `pause`, `resume`, `clear` and `end`, and reports `played`, with `done: true`
   only for an id that has ended and that it played to its last sample. When an id goes on after a pause, it reports `played` again. When
   its sound stops, `silent` goes out in order with the mic frames. Its `latencyMs` is
   `AudioContext.outputLatency`, or 200 ms where a browser doesn't have it, less the silence played
   at the end. Import it with `?url&no-inline`, so its name carries a hash: the host tells browsers
   to keep every file but `index.html` for a year, and a plain name would stay stale after an
   update.
3. Create the `AudioContext` inside the click that turns the mode on: iOS and Chrome keep a page
   silent otherwise.
4. The rest is the desktop's controller with phases 11 and 12, apart from the two additions here. It
   already gets turn events over SSE, and core's prompts fill the same stores in a browser page, so
   phase 12 works too. An email draft opens in the desktop window, as it does today. When an
   `email_compose` step starts, say "The email is waiting in Haruspex on your computer."
   haruspex-server has no window and doesn't offer that tool.
5. Before connecting, and before each retry, ask `/api/v1/voice/ready`; when it isn't, stop and show
   its reason. A request that gets no answer counts as a failed try. A socket that closes without
   one of phase 15's codes dropped: retry after 1, 2 and 5 s, then stop with "The connection to
   Haruspex was lost." Until then the sign says "Reconnecting…". A retry sends `takeTurns: true` when the old socket had changed to it,
   without a second notice, and restores `hold`. If an utterance had opened and neither its
   `Utterance` nor its `Dismissed` had come, or the drop was found by 45 s of silence from the host,
   say "I lost the connection for a moment. If you said something, please say it again.", but not
   while `paused`. The count of tries starts again after `Started`. With a code, stop at once and
   show the `Error` sentence.
6. What a reconnect does to the conversation:
   - 45 s with no message at all counts as a drop.
   - `Started` clears what the old engine had reported: `held` off, no utterance open, and the activity
     `working` when `busy()`, otherwise `listening`. `hold` is then sent only if page media still
     plays. `paused` stays. An open prompt counts as not read yet, so phase 12's step 2 reads it.
   - The controller keeps every sentence until its `Spoken` comes, except remarks, updates and what
     phase 12 says to get an answer to an open prompt. While there is no socket it keeps the new ones
     too, and after `Started` says them all in order. `hush` empties only those already given to
     `say`: reply sentences that wait for an open prompt's answer stay, and phase 11 still says what a
     pause cut. While `paused` they all wait.
   - After `Stopped`, a close is expected: don't retry. When the mic's track ends, stop with "The
     microphone or speakers were disconnected."
7. Hold a screen wake lock while it is on. A phone that locks or changes app stops the
   microphone: stop the conversation then and say so when the page is back. On a computer it goes on
   while another tab is in front.
8. Touch: with `(pointer: coarse)` a small arrow beside the mic opens the menu, since iOS sends no
   right-click. It has **Conversation** only; constant listening still needs the desktop app.
9. Guest chat doesn't get the item.
10. Update the guide: where it works, that audio goes only to the computer Haruspex runs on, and
   that a phone's screen must stay on.

## Build gate
`npm run check`, `lint`, `format:check`, `test`, `npm run e2e:ui`, `npm run build`,
`cargo test --workspace`, `node scripts/build-showcase.mjs`. The Guide check passes without a label.

## Test plan
- `browserIo` with a fake socket: framing, ids, clean-up of tracks and context, a retry that keeps
  taking turns, and two pages where the second one wins and the first doesn't retry.
- A drop half way through a read-back: it is read again once, and nothing of it plays after the
  answer. A drop while the host transcribes asks to say it again; one while `paused` says nothing.
- A drop during the sentence that explains an action: after the reconnect that sentence, then the
  read-back. The event stream coming back before the socket: "The answer is on screen." is heard.
- Drops, with a fake socket: an answer that streams in meanwhile is spoken after the reconnect; a
  sentence cut half way is said again; a video that ends meanwhile doesn't leave it held; one while
  the user talks doesn't leave it `hearing`; silence for 45 s reconnects.
- On haruspex-server, a tool in a user's `denied_tools` and a command outside their
  `command_reach` stay refused, whatever is said.
- Playwright (Chromium with a fake audio device playing phase 02's fixture): turn it on, see the
  user message, see speech start, turn it off, and the tab's mic sign goes out.
- By hand over Remote control: Chrome and Firefox on a desktop, Chrome on Android and Safari on
  an iPhone, on speaker, with barge-in and one approval.
- By hand on the phone's own speaker: a one-minute reply plays to the end and nothing is sent, and at
  least 8 of 10 short things said over long replies ("stop", "no", "hold on"), with at least 6 s of
  speech between them, get through.
- haruspex-server with two users talking at once.

## Commit
`feat(web): spoken conversation in the browser`

## Rollback
Revert the commit. The desktop and the host route are unaffected.
