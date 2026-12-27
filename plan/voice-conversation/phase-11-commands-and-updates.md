# Phase 11 — Spoken commands and progress

**Depends on:** 03, 07, 08, 10 · **Enables:** 12, 14, 16

## Goal
"Stop", "hold on", "I'm back" and "read the rest" work, fillers don't derail a reply, and long work
is never silent.

## Files touched
- `src/lib/audio/conversation/phrases.ts` and test: what a phrase means.
- `src/lib/audio/conversation/updates.ts` and test: what to say while working.
- `src/lib/audio/conversation/keptSpeech.ts`: what a pause kept from being said.
- `src/lib/audio/conversation/controller.svelte.ts`: use them, and the flag `paused`. Its test is
  `controller.commands.test.ts`; the fake engine and chat are in `conversationFakes.svelte.ts`, for
  both of its tests.
- `src/lib/components/MicButton.svelte`, `ConversationIndicator.svelte` and tests: "Paused. Say
  “I'm back”."
- `src/lib/audio/dictation.ts`: export `normalise` for reuse.
- `src/lib/components/searchStepLabels.ts` and test: `spokenStep(toolName, query)`.
- `src-tauri/crates/haruspex-core/src/code/session_title.rs` and its integration test: the call that names a
  Code session ran under the session's id, so its answer was spoken after the first reply, and its
  failure would have been told as the turn's.

## Steps
1. `readPhrase(text, context)` matches the whole phrase after `normalise`, never part of one. Said twice
   in one breath ("stop, stop") it counts too, but "uh-uh" is a no and not a filler:
   - Stop: "stop", "stop it", "please stop", "cancel", "cancel that".
   - Pause: "hold on", "hold on a second", "pause".
   - Resume: "i'm back" (also "i am back" and "im back"), "resume", "carry on".
   - Read on: "read the rest", "read it all", "read the whole thing". Since phase 14 also "keep reading",
     "start reading again" and the like, and after "stop" too: it goes on with the sentence cut off.
   - Filler: "mm", "mhm", "mm hm", "mm-hm", "uh huh", "hmm", "um", "uh". Also "oh", "ah", "oof", "ugh",
     "oops" and "ha ha", which the speech models write for a cough, and "thank you". Tim got that one
     without saying it, and it cut off the answer being spoken. Of 20 generated coughs and sneezes that
     Nano writes down so, 10 pass phase 04's check of how sure it is, three of them as near certain. So
     it is never sent, not even when it was meant.
   - "I don't know", which came the same way: a message only when the last sentence spoken ends in "?".
     Else it is filler.
   - Agreement: "ok", "okay", "right", "yeah", "yep", "sure", "got it", "i see".
2. Stop: `hush` and discard the rest of the reply's text; when a turn runs, `cancel()` it and say
   "Stopped." With nothing running it only silences. The words are not sent to the model. A turn can
   take a while to end, and gives what it is sent then back to the input box (phase 10): what is said
   after "stop" waits until the turn has ended, and is the next message.
3. Pause: `hush`, say "Okay, I'll wait.", and set `paused`. Until Resume:
   - every utterance but Resume is ignored, and one that is `interrupted` also sends `hush`;
   - nothing is spoken: no reply, remark, update, failure or phase 08 sentence. A running turn carries on.
   Resume sends `hush` first, then says "I'm here.", then what was missed: the failure of step 8, or
   the sentences phase 07 gave that weren't `Spoken`. Of those it says 3 and then "The rest is on
   screen.", or all of them when whole replies are read. "Read the rest" then says the others. A turn
   that is still running goes on being spoken as it streams.
4. Filler is always ignored. Agreement is ignored when it interrupted speech or while a turn runs,
   unless the last sentence spoken ends in "?", when it is an answer and is sent. An ignored
   phrase that interrupted speech sends `resume`, so speech carries on where it stopped, and the
   sentences after it follow. It isn't given to the target, so it doesn't end the answer. With
   Haruspex idle, "okay" is an ordinary message.
5. If 3 s pass after sending with nothing to say, say one of "Let me think.", "One moment." or
   "Let me see.", in turn. Once per user message.

   A question can come while a long answer is still being written and the voice, which said only its
   opening, is quiet. It waits for the answer's end, since that text is probably still wanted: only
   talking over the voice ends an answer (phase 10). The sentence after 3 s is then "I'll answer when
   this is written." That is when the words went to a running turn, `steered` hasn't come for them,
   and the model call has written text since they were sent. Someone who doesn't want to wait says
   "stop" first.
6. While a turn runs, a silence clock starts when speech ends, or when the message is sent if
   nothing was said. The first update comes after 20 s of silence, the next after 45 s more, then
   one every 120 s. A reply sentence sets the clock back to the start. An update is the current
   step: "Still working: reading a web page." `spokenStep` has short wording for the tools
   in `searchStepLabels.ts` and for the slow ones, such as commands and pictures. It leaves out paths,
   URLs and queries over 60 characters, and core knows a page only by its URL. With no step running, or
   one it has no words for, it says "Still working."
7. Remarks, updates and step 8's sentence are only for a turn whose reply this conversation speaks
   (phase 08 step 4), so a typed message stays silent. Remarks and updates are dropped, not queued,
   when a reply sentence arrives, when the user is speaking, while `held`, and while there is no
   socket.
   Outside a pause, the Resume phrases are ordinary messages.
   Read on, outside a pause, calls phase 07's `readRest()` and isn't sent. Over speech it sends
   `resume` first, so the rest follows what was being said. When nothing was held back, it is an
   ordinary message.
8. A failed turn says "Something went wrong. The details are on screen." A `cancelled` one
   says nothing, whoever cancelled it; one cancelled on screen also sends `hush`. A `failed` that comes
   when no reply is awaited does neither: it is the late end of a turn that was stopped before (phase 07
   step 3), and the end of the newer reply may still be playing.

## Build gate
`npm run check`, `lint`, `format:check`, `test`. The PR gets the `no-docs` label.

## Test plan
- "Stop the server when the tests finish" is a message, and "Stop." is a command.
- Each phrase with the punctuation and capitals the speech model gives it ("Hold on.", "I'm back!").
- "Okay" during the second of four sentences resumes it, and the third and fourth are spoken; "okay" when idle is sent; "yeah" over the end of "Do you want
  me to fix it?" is sent.
- A question while an answer streams in silence: "I'll answer when this is written." after 3 s, once,
  and the answer is written to its end. While a tool runs, or once the words are `steered`, the
  ordinary sentence. "Okay" there sends nothing.
- While paused, ten utterances send nothing, some of them over "Okay, I'll wait."; no update or
  failure is spoken; Resume is then audible, also when said over that sentence, and speaks the waiting reply. A
  video that plays and ends meanwhile leaves it paused.
- A typed message in the same chat gets no remark, no update and no failure sentence.
- A two-minute video over a long turn: nothing old is spoken when it ends.
- "Stop" says "Stopped." and nothing about a failure. The composer's Stop button silences it and
  says nothing.
- A turn stopped earlier fails after the newer turn is done, while its reply is still being spoken: the
  reply plays to its end, and nothing is said about a failure.
- "Read the rest" after a reply with a table: the table and what follows are spoken, and nothing is sent.
  Said over the opening, the opening ends first. With nothing held back, it is sent.
- "Hold on" after the first of three sentences, then "I'm back": the second and third are spoken.
- With a fake clock and a silent turn: a remark at 3 s, updates 20, 45 and 120 s after the last
  speech each time, and the 20 s wait again after a reply sentence.

## Commit
`feat(voice): spoken stop, hold on and progress updates`

## Rollback
Revert the commit. Conversation still works, without commands or updates.
