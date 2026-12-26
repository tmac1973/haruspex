# Phase 10 — Conversation in Shell, Code and notebooks

**Depends on:** 05, 06, 07, 08, 09 · **Enables:** 11, 12, 14, 16

## Goal
The same conversation in the Shell sidebar, Code sessions and the notebook chat, with speech
during a turn steering it everywhere.

## Files touched
- `src/lib/audio/conversation/codeTarget.ts`, `shellTarget.ts`, `notebookTarget.ts`, and tests;
  `tabTarget.ts` (what a tab's conversation talks to, for the key).
- `src/lib/audio/conversation/target.ts`: `surface`, `aloud()`, `blocked()`.
- `src/lib/stores/shell.svelte.ts`: `say(text)`, `spoken`, `aloud`, `coreSessionId`.
- `src/lib/stores/code/turnDriver.ts`, `coreDriver.ts`, `types.ts`, `steering.ts`: carry `spoken`,
  and what becomes of words no turn took.
- `src/lib/notebooks/notebookChat.svelte.ts`: carry `spoken`.
- `src/lib/components/code/CodeComposer.svelte`, `notebooks/NotebookChatPanel.svelte`,
  `shell/ChatSidebar.svelte`: pass a target to `MicButton`.
- In core, `agent/{types,model_call,loop_driver}.rs` and `chat/steering.rs`: words said over the
  reply (`interrupts`), with the field in the three steer commands and in core's API.
- `src/routes/+layout.svelte`: `Ctrl+Shift+F2` in each tab.
- `src/routes/shell/[id]/+page.svelte`, `code/[id]/+page.svelte`: the conversation's sign.

## Steps
1. Core session ids, for phase 07's events: the Code session's id; `notebook-<id>`; and for Shell
   `String(boundSessionId ?? 'shell-' + name)`, now a getter the turn uses as well.
2. Shell: `say(text)` sends a message, or calls `rpc.shell_steer_turn` while a turn runs. The words
   wait at the end of the thread, and go in it when the turn takes them (`steeringTaken`), as
   checkpoint guidance does. Only the conversation calls it: typing and dictating in the sidebar
   stay as they are.
3. Code: `say(text)`, which is `sendToSession` with `spoken: true`. It already steers.
4. Notebook: phase 09's `steerNotebookChat(id, text, { spoken: true })`, which sends a new message
   when no turn runs.

   In all three, core can accept words that no model call takes: a turn takes none once its last
   call has started. Words said aloud that a turn never took, or that core refused, are the next
   message, after a failed turn too. After Stop they go back to the input box.

   An answer can take half a minute to write, so words said over the reply (`Utterance` with
   `interrupted`) don't wait for it, in Chat too. `send(text, interrupts)` passes that on, and core
   ends the model call once it has written 400 characters and no tool call. What is written is the
   turn's answer, and the words are the next message. With less text, or a tool call, the turn goes
   on and its next call takes them as steering: a model often writes a line before it calls a tool.
5. A Code session or Shell tab whose folder is missing, or which is closed, refuses to start with the
   composer's own reason. Closing it during a conversation ends the conversation.
6. When a background command finishes and the session starts a turn by itself, speak that reply
   if the last message from the user was spoken: in `short`, or in `all` when whole replies are read
   (phase 07). The target's `aloud()` says whether the turn that runs was opened by speech, so
   that core was told to write its reply to be heard.
7. For a session, chat or notebook on another computer (`peer`), the menu item is disabled:
   `title` "Conversation works with this computer's sessions."
8. In a detached Code or Shell window the conversation belongs to that window. Starting a second
   one elsewhere gives phase 05's "in use" message. That window has no header, so its bar shows
   the conversation's sign: the Shell sidebar can be hidden while the microphone is on.

   In one window, only the mic of the chat or session it belongs to shows the conversation: same
   tab (`surface`) and same `key`. Every other mic is disabled, and its `title` says which
   conversation uses the microphone. The header's sign shows it everywhere.
9. `Ctrl+Shift+F2` opens the notebook's chat or the Shell sidebar first when it is hidden. Where a
   tab has nothing to talk to, a toast says so.

## Build gate
`npm run check`, `lint`, `format:check`, `test`, `npm run e2e:ui`. The PR gets the `no-docs`
label: nothing shows in a release build.

## Test plan
- Each target: send, steer, cancel, busy, label and closed, against mocked stores.
- Shell steering during a turn is delivered, shown and saved once. Typed messages, push-to-talk
  and constant listening in the sidebar behave as before.
- In core: words said over an answer end it, and what was written is saved. Words said over thinking
  or a line before a tool don't, nor do typed ones.
- By hand in a dev build: ask Code to run the tests and correct it while it works; ask the
  Shell assistant about the last command; ask a notebook to add a card.

## Commit
`feat(voice): add spoken conversation to shell, code and notebooks`

## Rollback
Revert the commit. Chat keeps its conversation mode.
