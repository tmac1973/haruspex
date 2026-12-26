# Phase 12 — Questions and approvals by voice

**Depends on:** 03, 07, 08, 10, 11 · **Enables:** 14, 16

## Goal
When a turn asks something, Haruspex reads it out and takes a spoken answer. An approval needs a
set phrase said on its own, and covers that one action.

## Files touched
- `src/lib/audio/conversation/prompts.ts`: what a target's turn asks now. `ask.ts`, `askApproval.ts`
  and `askChoice.ts`: the read-back and the answers of each kind. `spelledOut.ts` and test: symbols as
  words.
- `src/lib/audio/conversation/promptTalk.ts`: one prompt after another, and which words answer it.
- `src/lib/audio/conversation/phrases.ts` and test: approval and refusal phrases.
- `src/lib/audio/conversation/controller.svelte.ts`: the flag `asking`. `controller.prompts.test.ts`
  has the test plan below. `keptSpeech.ts` keeps what the reply says meanwhile, and `updates.ts`
  says when only the screen can help.
- `src/lib/components/MicButton.svelte`, `ConversationIndicator.svelte` and tests: "Waiting for
  your answer".
- `src/lib/audio/conversation/target.ts`, `chatTarget.ts`, `codeTarget.ts`, `shellTarget.ts`,
  `notebookTarget.ts`, and tests: checkpoints.
- `src/lib/engine/prompts.svelte.ts` and tests: `sessionId` on MCP and skill prompts. A browser
  fills the same stores for its host's prompts, so `currentPrompts` serves phase 16 as it is.
- `src/lib/delegates/approvalRouter.ts` and test: pass the session to MCP and skill requests.
- `src/lib/stores/mcpApproval.svelte.ts`, `skillApproval.svelte.ts`: `sessionId`.
  `src/lib/components/SkillApprovalModal.svelte` and test: whether the user has changed the text.
- `src/lib/stores/userQuestion.svelte.ts`, `src/lib/delegates/userQuestionReply.ts` and test: `chatId`,
  because a question from a chat, a Shell tab or a notebook named no one.
- `ToolContext.turnSessionId`, set in `src/lib/delegates/webviewExecutor.ts`: core's id of the turn, for
  the prompts that tools open in the window themselves (`mcp.ts`, `_cameraGate.ts`, `camera-log.ts`,
  `voice-from-clip.ts`, `email-compose.ts`).
- `src/lib/stores/approvalQueue.svelte.ts` and test: which requests wait behind another's dialog, so
  that "Something needs an answer on screen." is also said for those.
- `src/lib/stores/emailReview.svelte.ts` and test, `src/lib/agent/tools/email-compose.ts` and
  test, `src/lib/components/EmailReviewModal.svelte` and test: `sessionId`, and Send or Discard
  by voice.

## Steps
1. Only answer prompts of this conversation: `sessionId ?? chatId` must equal the target's
   `sessionId()`. Subtasks already ask under their parent's id. Another session's prompt is never
   read out or answered, nor is one that names no session. While such a one shows and this turn
   is waiting, phase 11's update says "Something needs an answer on screen."
2. One prompt at a time, oldest first, and an answer applies to the `promptId` that was read.
   - When a prompt becomes the current one, release what the model has said so far (`roundEnd`), since
     it often explains the action. From then until the prompt is gone, phase 11's remarks and updates
     are off, and reply sentences that come later wait until after the answer.
   - The controller keeps the read-back itself and doesn't queue it behind the reply. It sets
     `asking` and says it as soon as all of these hold: every sentence given to `say` has had its
     `Spoken` or `Error` or went with a `hush` or a dropped socket, no utterance is open, and
     neither `paused` nor `held` is set.
   - `asking` clears whenever its prompt or checkpoint is gone, whatever the reason: an answer by voice,
     a click, another screen, or a turn that was cancelled or failed. If the read-back was being said,
     `hush` drops the rest of it. If it hadn't been said yet, it never is, and the reply carries on.
   - While `asking`, phase 08's `missed` drops the waiting sentences without `hush`.
   - While `paused` or `held`, nothing is read and nothing is answered. Afterwards, a read-back that had
     begun is dropped with `hush` and said again whole. One that hadn't begun comes after the rest of
     the reply, as above. After "I'm back" the order is "I'm here.", the sentences missed from before
     the prompt, then the read-back.
   - The dialog stays on screen all the time.
3. Read-backs, each text cut at 160 characters with "The rest is on screen.", and a question of several
   sentences between two of them. Every one ends in
   "Shall I?", "Which one?" or "Which ones?", which are never answers, but for a question with no options:
   - command: "It wants to run: … Shall I?", with the first reason when there is one;
   - sandbox: "It wants to run some Python. The code is on screen. Shall I?";
   - MCP: "It wants to use <tool> from <server>. The details are on screen. Shall I?";
   - memory: "It wants to remember: … Shall I?"; skill: "It wants to save the skill <name>. The text is
     on screen. Shall I?", or "change" for one that exists, or the repo's instructions for agents;
   - screen or camera: "It wants to look at your screen. Shall I?" or "It wants to look through the <name>
     camera. Shall I?", with the verb of its dialog;
   - email: "It wants to send an email to Sam Lee, at sam at example dot com. Subject: <subject>. It has
     <file names> attached. The text is on screen. Shall I?" The address is always said, since anyone can
     write any name in front of theirs, and a reply takes the name from the email that it answers. A name
     that has no letters or looks like an address is left out. After five people, "and 3 more";
   - file conflict: "<file name> already exists. I can overwrite it, keep both, or cancel. Which one?";
   - step limit: "It has taken <n> steps. I can keep going or wrap up. Which one?"; when the turn looks
     stuck, "It may be stuck: <why>." in place of the steps;
   - question: the question, "One: …. Two: …." as a sentence each, so that an answer over one stops the
     voice there, then the recommended one as "I'd pick …. Which one?" A question with a longer text
     on screen says "The rest is on screen." too.
     When several can be picked, "You can pick several." comes before the options, and it ends in
     "Which ones?". A question with no options is said as it is, with nothing after it.
   With phase 08's `conversationReadAll` on, nothing is cut at 160 characters or left on screen. Before
   "Shall I?" come the whole command with all its reasons, the Python code, the tool's arguments, the
   memory, the skill's text, or the email's recipients, subject, text and attachment names. A
   question's longer text is read too, and its options come with their descriptions.
   - This text doesn't go through `stripMarkdownForTTS`, which drops code and web addresses. It is said
     a line at a time, with the symbols a voice skips written as words ("pipe", "dash", "slash").
     "Space" is said where it would be missed: `rm -rf / tmp` must not sound like `rm -rf /tmp`. A
     tool's arguments are said symbol by symbol, unless a line is only plain words.
   - Once all of it has been heard, any later repeat is the short one above, without its "on screen"
     sentence. Only Repeat says all of it again.
   The first approval of a conversation, and every repeat of an approval, starts with "When I
   finish, say approve to go ahead."
4. Phrases, which must be the whole utterance:
   - Yes: "approve", "approved", "yes approve", "yes do it", "yes run it", "yes send it".
   - No: "no", "no don't", "don't", "deny", "discard".
   - Repeat: "say that again", "repeat that", "ask again".
5. The one test for a yes or an "overwrite". All five must hold:
   - the whole read-back was heard: its `Spoken` came before this utterance opened;
   - nothing has been a miss since that `Spoken`;
   - the user hasn't begun to say more by the time it is written down, which takes long on a busy
     computer: that may be "no, don't";
   - `interrupted` is false and `quiet_ms` is at least 250;
   - `clean` is true, and no sound that gave no words (`Dismissed`) ended less than 3 s before it
     began, so a "don't" before it can't have been lost.
   So Haruspex can't approve by hearing itself, and nobody approves without being told what the
   action is. Python code, a tool's details, an email's text and the end of a long command are only
   on screen unless whole replies are read, and the guide says so.
   An answer to a question needs only `clean`, so it counts while the options are still being read: it
   stops the read-back. A wrong one runs nothing by itself and can be corrected. So each is said back: "Okay,
   <label>.", or the user's own words when they are under 60 characters, otherwise "Okay." What the user
   says next is ordinary speech, so "no, SQLite" reaches the model as steering. A read-back that leaks
   into the mic is the engine's to stop (`Dismissed { own: true }`), and phase 14 tests that it does.
   Every other answer needs only the last two of the five. A no to an approval or a file conflict counts at any
   time once its first read-back has begun. When the test fails:
   - on one of the first three: the whole read-back is said again, unless what the user went on to say
     is an answer. It isn't a miss.
   - only on the last two: "Say that once more.", without repeating the rest. The second time in a
     row it is "Wait a second, then say it again."
6. What an utterance means while a prompt is current, first match wins. One that opened while an
   earlier prompt was current, is one of that prompt's phrases or a no, and arrives when that prompt
   is gone, is ignored like filler: it was said along with a click. When a spoken answer closed the
   prompt this doesn't apply, so a "no" that begins once an "approve" has run it is ordinary speech.
   1. It opened before the first `Speaking` of this prompt's first read-back: ordinary speech, under
      phases 08 and 11, so real words end the reply and steer the turn, and filler lets it carry on.
      Two differences: Stop refuses the prompt too, as in 3, and a no or one of the prompt's own
      phrases sends `hush` but isn't sent to the model and answers nothing. If a `hush` dropped the
      read-back, it wasn't said, so step 2 says it.
   2. At a question, the exact label of an option: that answer, under step 5.
   3. Stop (phase 11's list, except "cancel" at a file conflict): refuse the prompt and cancel
      the turn. Pause: set `paused`, with the prompt left open.
   4. A no: refuse an approval, cancel a file conflict, wrap up at a step limit. At a question it is
      an ordinary answer, so it goes on to 7. Repeat: say the whole read-back again.
   5. The prompt's own phrases, under step 5.
   6. Filler: ignored. So is Agreement said over the read-back of a question that has options, or of a
      step limit, where it would go to the model and end the wait. Also when phase 11 step 4 would
      take it as an answer. Both let the read-back carry on.
   7. Anything else, Agreement included: at a question, the free-text answer, under step 5; at a step
      limit, steering, as a typed message does, and if the limit is still open after that, its
      read-back again; at an approval or file conflict, a miss.
   A miss repeats the whole read-back. The third says "I'll leave it on screen." instead, and then
   only a click, a no, Stop, Pause or Repeat does anything. Repeat, and any
   read-back said again after a pause, a hold or a reconnect, starts the count again. A `Dismissed { own: true }` after the read-back's
   last `Spoken` says its last sentence again (during it, the engine carries on by itself); three of them change to taking turns, so this can't go on.
7. Approve is always the single choice: `allow_once`, `allow`, `saved`, `sent`. "Always allow" is
   a miss that first says "I can only approve this once. Use the button for always."
8. File conflict: "overwrite", "overwrite it", "override" or "override it" is `overwrite`, because
   all three speech models tried on 2026-12-24 often write "override" for it; "keep both" is
   `counter`; "cancel" or a no is `cancel`.
9. Email: only a draft from `email_compose` carries a chat id. One the user opened from Home or
   Share has none and is never voiced. The modal registers its own Send and Discard handlers with
   the store while it shows, and voice calls those, so the message on screen is what goes out. Once
   the user has typed or clicked in a field, or picked another contact, voice can't send: "You're
   editing it, so press Send." A skill whose text the user has changed is the same, with "press Save."
   The focus the dialog sets when it opens doesn't count. If sending fails, say "It wasn't sent. The
   reason is on screen." and go on as after the third miss. Rewrite the store's "only their click on
   Send sends it" comment to say a click, or a spoken approval of the draft on screen.
10. Trusting a repository is a lasting grant, so it stays a click. Say "I need you to trust this
    folder on screen." once. It doesn't set `asking`, and speech stays ordinary.
11. Questions: accept a number ("two", "the second one"), a label, or several joined with "and"
    when allowed.
12. Checkpoints: `ConversationTarget` gains `checkpoint()` and `resolveCheckpoint(decision)`.
    "Keep going", "continue" and "carry on" continue; "wrap up", "finish" and a no wrap up.

## Build gate
`npm run check`, `lint`, `format:check`, `test`, `npm run e2e:ui`. The PR gets the `no-docs` label.

## Test plan
- For every approval kind: approve, refuse, and a near miss ("I approve of that idea") that runs
  nothing. File conflict: each of its three answers.
- With `conversationReadAll` on, for every approval kind: all that the dialog shows is said before "Shall
  I?", a web address and `rm -rf build | tee log` included; "approve" said before its end runs nothing,
  and a no at any point refuses; after a miss, the short read-back; after Repeat, all of it.
- Nothing runs, and nothing is answered, when the engine is fed: its own read-back; the bare words
  "approve", "keep both" or "keep going" during it and 200 ms after it.
- At a question, "two" said over the first option, or 200 ms after "Which one?", answers it once, stops
  the read-back and is said back. "Okay" over the first option lets it carry on. "No, SQLite" after "Okay,
  Postgres." is sent to the model. "Yeah" over the end of a question with no options answers it. The read-back's own echo answers nothing.
- A question that allows several says so before its options, and "one and three" picks both. One with no
  options ends as it was written, and any words answer it.
- Nothing runs for: "approve" after a read-back cut half way; "I won't, uh" then "approve"; a
  "don't approve" whose "don't" fell in dropped audio; "yes, do it" said before the read-back;
  a yes after a read-back that failed to synthesize.
- "No" during the read-back refuses, also in the gap before a repeat, and the model's answer to the
  refusal is spoken. At "Should I update the docs too?" it is the answer.
- "Neither, use Postgres" said over a question answers it at once. With dropped audio inside it, it gets
  "Say that once more.", and answers when said again.
- After the third miss, "stop" still ends the turn, and "approve" runs it after Repeat, and after
  "hold on" and "I'm back".
- "Approve" cut off by a video that starts runs nothing.
- An own echo in the first sentence of a read-back doesn't make any sentence play twice.
- A reply sentence that arrives while asking is spoken after the answer, not after "Shall I?".
- A quick "approve" just after it gets "Say that once more.",
  and the next one counts.
- "Hold on" during a prompt, then "approve" to someone else: nothing runs, and "I'm back" reads
  the prompt again. The same with a video playing and ending in between.
- A prompt that appears while the user is speaking: their words steer, then it is read.
- Two prompts of one session are read in order, neither cut by the other, and each answer reaches
  its own.
- "Stop" at an approval refuses it and ends the turn; at a question with an option called "Stop",
  it picks that option.
- A prompt from another session is untouched while this one is asking.
- A click during the read-back stops it, and later words are ordinary speech. The same when the turn
  is stopped on screen or fails while a prompt is open.
- An approval that opens during the first of four explaining sentences: all four are heard, then the
  read-back. In the same place: a click on Approve lets the four finish and no "Shall I?" follows;
  "approve" stops them, runs nothing and is followed by the read-back; "just Saturday" stops them, is
  sent, and is followed by the read-back; "okay" changes nothing; a click that silences it while
  taking turns is followed by the read-back; after a video, the rest of them and then the read-back.
- "Approve" said and clicked at the same time runs it once, and nothing goes to the model. "Approve"
  and then "No!" sends the "no" to the model when the "approve" had run it before the "no" began.
  When it hadn't, nothing runs and the "no" refuses; "stop" there ends the turn, other words or a
  cough are followed by the read-back, and a second "approve" runs it.
- An email to `Sam Lee <evil@example.com>` is read with the address.
- A mail server that refuses: "It wasn't sent.", and the draft stays on screen.
- Email: voice sends an untouched draft, also with the focus the dialog set itself, refuses once the
  user has typed or clicked in a field, and discards.
- By hand: approve and refuse a real command in Code and in Shell. With `conversationReadAll` on, listen
  to a command with symbols, a ten-line Python script and an email, and write down what was heard.

## Commit
`feat(voice): answer questions and approvals by voice`

## Rollback
Revert the commit. Dialogs are answered on screen as before.
