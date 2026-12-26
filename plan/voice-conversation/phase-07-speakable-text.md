# Phase 07 — From streaming answer to spoken sentences

**Depends on:** 06 · **Enables:** 08, 10, 11, 12

## Goal
Turn a reply into sentences to speak while it is still streaming: first sentence out as soon as
it is finished, no reasoning, and by default nothing of what is meant for the screen.

## Files touched
- `src/lib/audio/conversation/speechFeed.ts` and `speechFeed.test.ts`: `SpeechFeed`, how much is said.
- `src/lib/audio/conversation/replyScanner.ts`: the paragraphs and blocks of a streaming reply.
- `src/lib/audio/conversation/sentences.ts`: sentences, and their markdown taken out.
- `src/lib/audio/conversation/fixtures/live-replies.json`: phase 06's live replies.
- `src/lib/audio/conversation/turnEvents.ts` and `turnEvents.test.ts`: one session's core events
  as `text`, `round`, `step`, `steered`, `missed`, `done` and
  `failed { cancelled }`.

## Steps
1. `SpeechFeed` has `push(delta)`, `roundEnd()`, `finish()`, `readRest()` and `onSentence(text)`. One
   feed serves one reply; `readRest()` still works after `finish()`.
   - Drop `<think>` text with `splitThinkChannels` from `#lib/markdown.ts`, and a tool call that the
     model wrote as text with `stripToolCallArtifacts`.
   - A *block* is a table, a code block, a heading or a list. Hold a line back until it is known
     whether it starts one. Pass what is spoken through `stripMarkdownForTTS`, a block only once it,
     or its list item, has closed.
   - A sentence ends at `.`, `!`, `?` or `…` followed by white space, or at the end of a
     paragraph or list item. Not after "e.g.", "i.e.", "etc.", "vs.", "Mr.", "Mrs.", "Ms.",
     "Dr." or "St.". Numbers and versions such as 0.3.4 have no space after the dot.
     Not inside a code span or a link's text.
   - Under 12 characters joins the next sentence, unless it is all there is. In `opening` it is all there
     is when a block follows: "Yes." and then a list says "Yes."
2. `new SpeechFeed({ read })` says how much is spoken. Each round starts afresh, so a list in a
   remark doesn't silence the answer.
   - `opening`, for a reply to a spoken turn: speech ends where the first block after a spoken
     sentence starts, or with the paragraph that says that something is "on screen", since models go on
     with plain paragraphs there too. Nothing after it is spoken. A block before the first sentence is
     passed over. No remark is added, since phase 06's hint has the model say that the rest is on screen.
   - `short`, for any other reply the conversation reads (one steered by voice, or one that follows
     a finished background command): 3 sentences, so remarks don't use up the answer's, then "The
     rest is on screen." List items count as sentences, and headings are passed over. Code blocks and
     tables are silent, and the first of each becomes "There's code on screen." or "There's a table on
     screen."
   - `all`, for every reply when whole replies are read (phase 08's `conversationReadAll`): no limit.
     Headings and list items are sentences. Tables are read as F3 reads them: by column, or by row when
     `ttsReadTablesByColumn` is off (the option `tablesByColumn`). A code block becomes "There are 12
     lines of code here."
   - In `opening` and `short`, a reply whose last round has a block and no sentence says "It's on
     screen.", unless a remark has just said what is there.
   - `opening` and `short` pass over a line of bold text alone right above a block, unless nothing has
     been said yet, and the names of sources: a paragraph that starts with "Sources:" or the like in
     one of Nano's languages, a list or paragraph under such a heading, and a sentence of links alone.
     `readRest()` still gives them. Added before phase 14, after live replies had both read out.
   - `readRest()` speaks what the current or last reply held back, as `all` does, and then what still
     streams in. It returns false when nothing was held back.
3. `turnEvents(sessionId: () => string, handlers)` asks for the id on each event, because a Shell
   tab's id changes when its terminal starts. It uses `registerCoreEventListener`: `tokenDelta` (skipping
   `provisional`), `toolRoundStart`, `toolStep`, `steeringTaken`, `turnComplete`, `turnError`. All four surfaces
   run their turns in core, so one source covers them, in a browser too.
   `toolRoundStart` comes at the start of every model call, before its text, so a remark made
   before a tool call can't wait for it: the first `step` of a round ends the text before it.
   `turnEvents` sends `round` for both, so `round` always means `roundEnd()`. Of the steps only a
   `running` one does this, which is always a tool's first.
   A stopped turn can end after the next has started, behind a slow tool, and its `failed` isn't the new
   turn's. So one turn is current, and the events of any other are dropped. Only `toolRoundStart`,
   `tokenDelta` and `steeringTaken` make a turn current: a stopped turn sends none of them, though it
   still sends steps and its end. With no current turn (before the first, after one has ended, after a
   resync or a new session id) every turn is heard.
4. After `registerResyncListener` fires, part of the reply was missed: send `missed`. Phase 08 says
   what the conversation does then.

## Build gate
`npm run check`, `npm run lint`, `npm run format:check`, `npm run test`.

## Test plan
- A Shell id that changes mid-conversation still matches.
- The same reply gives the same sentences whether it arrives whole, by word or by character.
- "Use version 0.3.4. It fixes that." is two sentences; "e.g. this one" is not split.
- A fence split across deltas is never spoken; two tables give one remark in `short` and none in
  `opening`.
- `opening`, on the three replies of phase 06's live check: speech ends before the table or the list, or
  with "Details … are on screen." A paragraph that says so and goes on is spoken to its end. A
  heading first and then a sentence: the sentence is spoken. Only a list: "It's on screen." A list in a
  remark: the answer after it is still spoken.
- `all`, on the same replies: every sentence, list item and table cell is spoken once, and code gives its
  length only.
- `readRest()` after `opening` or `short` gives what was held back, once, also while the reply still
  streams.
- Text before a tool call is spoken as the tool starts, even with no full stop.
- In `short`, a ten-sentence answer gives three and the closing remark, also after three remarks in
  earlier rounds.
- Events of another session are ignored.
- A stopped turn ends after the next one has started: the new one goes on, also when nothing was heard of
  the old one before.
- A resync gives one `missed`.

## Commit
`feat(voice): turn a streaming answer into sentences to speak`

## Rollback
Revert the commit. Nothing imports it yet.
