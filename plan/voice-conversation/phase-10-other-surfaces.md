# Phase 10 — Conversation in Shell, Code and notebooks

**Depends on:** 05, 06, 07, 08, 09 · **Enables:** 11, 12, 14, 16

## Goal
The same conversation in the Shell sidebar, Code sessions and the notebook chat, with speech
during a turn steering it everywhere.

## Files touched
- `src/lib/audio/conversation/codeTarget.ts`, `shellTarget.ts`, `notebookTarget.ts`, and tests.
- `src/lib/stores/shell.svelte.ts`: `steer(text)`, `spoken`, `coreSessionId`.
- `src/lib/stores/code/turnDriver.ts`, `coreDriver.ts`, `types.ts`: carry `spoken`.
- `src/lib/notebooks/notebookChat.svelte.ts`: carry `spoken`.
- `src/lib/components/code/CodeComposer.svelte`, `notebooks/NotebookChatPanel.svelte`,
  `shell/ChatSidebar.svelte`: pass a target to `MicButton`.
- `src/routes/+layout.svelte`: `Ctrl+Shift+F2` in each tab.

## Steps
1. Core session ids, for phase 07's events: the Code session's id; `notebook-<id>`; and for Shell
   `String(boundSessionId ?? 'shell-' + name)`, now a getter the turn uses as well.
2. Shell: `steer(text)` calls `rpc.shell_steer_turn` and adds to `liveSteering`, which already
   shows and saves. Refused means the turn has ended, so send it as a new message. Only the
   conversation calls it: typing and dictating in the sidebar stay as they are.
3. Code: `send(text, { spoken: true })`. `sendToSession` already steers.
4. Notebook: `sendNotebookChat(id, text, { spoken: true })`, or phase 09's steering when busy.
5. A Code session or Shell tab whose folder is missing, or which is closed, refuses to start with the
   composer's own reason. Closing it during a conversation ends the conversation.
6. When a background command finishes and the session starts a turn by itself, speak that reply
   if the last message from the user was spoken: in `short`, or in `all` when whole replies are read
   (phase 07).
7. For a session, chat or notebook on another computer (`peer`), the menu item is disabled:
   `title` "Conversation works with this computer's sessions."
8. In a detached Code or Shell window the conversation belongs to that window. Starting a second
   one elsewhere gives phase 05's "in use" message.

## Build gate
`npm run check`, `lint`, `format:check`, `test`, `npm run e2e:ui`. The PR gets the `no-docs`
label: nothing shows in a release build.

## Test plan
- Each target: send, steer, cancel, busy, label and closed, against mocked stores.
- Shell steering during a turn is delivered, shown and saved once. Typed messages, push-to-talk
  and constant listening in the sidebar behave as before.
- By hand in a dev build: ask Code to run the tests and correct it while it works; ask the
  Shell assistant about the last command; ask a notebook to add a card.

## Commit
`feat(voice): add spoken conversation to shell, code and notebooks`

## Rollback
Revert the commit. Chat keeps its conversation mode.
