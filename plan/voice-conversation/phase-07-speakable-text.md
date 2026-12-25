# Phase 07 — From streaming answer to spoken sentences

**Depends on:** 06 · **Enables:** 08, 10, 11, 12

## Goal
Turn a reply into sentences to speak while it is still streaming: first sentence out as soon as
it is finished, no code, no tables read cell by cell, no reasoning.

## Files touched
- `src/lib/audio/conversation/speechFeed.ts` and `speechFeed.test.ts`: `SpeechFeed`.
- `src/lib/audio/conversation/turnEvents.ts` and `turnEvents.test.ts`: one session's core events
  as `text`, `round`, `step`, `steered`, `missed`, `done` and
  `failed { cancelled }`.

## Steps
1. `SpeechFeed` has `push(delta)`, `roundEnd()`, `finish()` and `onSentence(text)`.
   - Drop `<think>` text with `splitThinkChannels` from `#lib/markdown.ts`.
   - Hold back an open fence, table or list item until it closes, then pass finished blocks
     through `stripMarkdownForTTS`.
   - A sentence ends at `.`, `!`, `?` or `…` followed by white space, or at the end of a
     paragraph or list item. Not after "e.g.", "i.e.", "etc.", "vs.", "Mr.", "Mrs.", "Ms.",
     "Dr." or "St.". Numbers and versions such as 0.3.4 have no space after the dot.
   - Under 12 characters joins the next sentence, unless it is all there is.
   - Code blocks and tables are silent. With a `limit`, the first of each becomes "There's code
     on screen." or "There's a table on screen.". Without one, the reply was written with phase
     06's hint, which already says so. A reply that ends with nothing spoken but a block says
     "It's on screen."
2. `new SpeechFeed({ limit })`: `null` for a reply to a spoken turn. For any other reply the
   conversation reads (one steered by voice, or one that follows a finished background
   command), `limit` is 3 sentences in each
   round, so remarks don't use up the answer's, then "The rest is on screen."
3. `turnEvents(sessionId: () => string, handlers)` asks for the id on each event, because a Shell
   tab's id changes when its terminal starts. It uses `registerCoreEventListener`: `tokenDelta` (skipping
   `provisional`), `toolRoundStart`, `toolStep`, `steeringTaken`, `turnComplete`, `turnError`. All four surfaces
   run their turns in core, so one source covers them, in a browser too.
   `toolRoundStart` comes at the start of every model call, before its text, so a remark made
   before a tool call can't wait for it: the first `step` of a round ends the text before it.
4. After `registerResyncListener` fires, part of the reply was missed: send `missed`. Phase 08 says
   what the conversation does then.

## Build gate
`npm run check`, `npm run lint`, `npm run format:check`, `npm run test`.

## Test plan
- A Shell id that changes mid-conversation still matches.
- The same reply gives the same sentences whether it arrives whole, by word or by character.
- "Use version 0.3.4. It fixes that." is two sentences; "e.g. this one" is not split.
- A fence split across deltas is never spoken; two tables give one remark with a limit and none without.
- Text before a tool call is spoken as the tool starts, even with no full stop.
- With a limit of 3, a ten-sentence answer gives three and the closing remark, also after three
  remarks in earlier rounds.
- Events of another session are ignored.
- A resync gives one `missed`.

## Commit
`feat(voice): turn a streaming answer into sentences to speak`

## Rollback
Revert the commit. Nothing imports it yet.
