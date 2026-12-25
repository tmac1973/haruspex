# Phase 08 — Conversation in Chat

**Depends on:** 02, 03, 04, 05, 06, 07 · **Enables:** 10, 11, 12, 13, 14, 16

## Goal
The first whole conversation. In Chat: right-click the mic → **Conversation**, talk, hear the
answer, talk over it. The menu item is hidden in release builds until phase 14.

## Files touched
- `src/lib/audio/conversation/io.ts`: `ConversationIo` interface and `conversationIo()`, which is
  `null` outside Tauri until phase 16. Without one, the menu item and shortcut don't exist.
- `src/lib/audio/conversation/desktopIo.ts`: it over phase 05's commands.
- `src/lib/audio/conversation/target.ts`: `ConversationTarget`.
- `src/lib/audio/conversation/chatTarget.ts`: a chat by id.
- `src/lib/audio/conversation/controller.svelte.ts` and tests: `Conversation` and the store.
- `src/lib/audio/voiceCapture.svelte.ts`: status `conversation`; share the media hold.
- `src/lib/components/MicButton.svelte` and test: menu item, states, click.
- `src/lib/components/ConversationIndicator.svelte` and test: the header sign.
- `src/lib/components/ChatView.svelte`, `src/routes/+layout.svelte`: wiring and the shortcut.
- `src/lib/stores/chat/turnDriver.ts`, `coreDriver.ts`, `src/lib/stores/chatRun.svelte.ts`: carry `spoken`.
- `src/lib/stores/settings/types.ts`, `defaults.ts`, `sqliteSync.ts`,
  `src-tauri/crates/haruspex-core/src/settings/{sections.rs,personal.rs}`: `voiceConversationPreview`,
  and `conversationReadAll`, each user's own as `ttsVoice` is.
- `src-tauri/crates/haruspex-core/src/prompts/spoken.rs` and its callers in `chat/turn.rs`,
  `shell/turn.rs` and `code/turn.rs`: the wording for whole replies.

## Steps
1. `ConversationTarget`: `surface`, `key`, `sessionId()`, `label()`, `busy()`,
   `send(text): Promise<boolean>`, `cancel()`, `show()`, `closed()`. It acts on a stored
   session, not on a mounted composer, because `ChatView` unmounts when you leave the tab.
2. `chatTarget(id)`: `send` is `sendMessageTo(id, text, [], undefined, { spoken: true })`, which
   already steers a running turn; `busy` is `runFor(id).busy`; `cancel` is `cancelGeneration(id)`;
   `show` sets the Chat tab and the active conversation. With no chat open, make one first with
   `createConversation()`. `ChatRun.spoken` holds the flag for the request and is cleared when the turn
   ends, so Retry and typed messages are not spoken turns.
3. `Conversation` (injected io, target and clock) keeps an activity (`starting`, `listening`,
   `hearing`, `working`, `speaking`, `off`) and, apart from it, the flag `held`. Phase 11 adds the
   flag `paused` and phase 12 `asking`. No activity or other flag ever clears a flag; the button
   shows `held`, then `paused`, then `asking`, then the activity.
   - `Utterance` → when `interrupted`, `hush` first; then send it.
   - After an interrupting utterance that was sent to the target, reply text is dropped until
     `steered` (core has handed the words to the model) or a new turn. So the rest of the old reply
     is never spoken, and an answer with no tool call is. An utterance that isn't sent, as some
     aren't from phase 11 on, drops nothing by itself. Start dropping before calling `send`, since
     `steered` can come first, and stop if it returns false.
   - Reply sentences → `say` in order.
   - `missed` does nothing unless a reply this conversation speaks is awaited: no `done` or `failed`
     has come for it. Then `hush`, drop the rest of that reply, and say "The answer is on screen."
     when the turn ends, or at once when `busy()` says it already has.
   - `send` returned false → say "I couldn't send that.", and show the words in a toast so they
     can be copied. The composer may not be mounted, so nothing is put there.
   - `Dismissed { failed }` → say "I didn't get that. Please say it again." When it came over speech,
     say nothing: the speech carries on, which shows that it wasn't heard. After three failed with no
     `Utterance` between them, say "I can't hear you now. The reason is on screen.", go `off` when
     that sentence has ended in any way, or at once when it can't be said, and leave the last `Error` in the toast.
   - `Error` and `Notice` → a toast with the message; keep listening. A `Notice` says that whisper took
     over from Nano. `Held` sets and clears `held`.
   - `Stopped { Device }` → `off`, toast "The microphone or speakers were disconnected."
   - A failed start → `off`, and a toast with the reason (a failed download, no microphone, or
     "The microphone is in use by a conversation").
4. Speak a reply only when the last message in the target came from this conversation. A typed
   message in the same chat gets a silent, normal answer.
   How much of it is spoken is phase 07's `read`: `all` when `conversationReadAll` is on, otherwise
   `opening` or `short`. Its `tablesByColumn` is the setting `ttsReadTablesByColumn`.
5. `ConversationIo.start()` does all the preparation, since a browser's host does it differently.
   `desktopIo` gets speech to text ready (`ensureSpeechReady`), then phase 02's turn model, then
   `tts_initialize`, with the button showing "Downloading…" as now, then starts the engine. It drops
   events of another `session`, since a plain `listen` hears other windows' too, and keeps those that
   come before `voice_conversation_start` has returned the id, as `Started` can.
6. `MicButton` takes an optional `conversationTarget`. The menu gets **Conversation** under
   **Constant listening** only when it has one, so in this phase only in Chat. One item is
   disabled while the other is on. While a conversation is on in this window, a click on any mic
   button turns it off, and the `title` names the conversation. After `TakingTurns`, a click while
   it speaks silences it instead, and drops the rest of that reply. Each state has its own ring and `title`.
7. `Ctrl+Shift+F2` in `+layout.svelte`: turns off a conversation that is on in this window,
   whatever tab shows. Otherwise it starts one for the current tab; in this phase only the Chat
   tab has a target, and elsewhere it does nothing.
8. `ConversationIndicator`, beside `CameraIndicator`: a mic sign, the state and the target's label.
   A click opens the conversation; its × turns it off. A detached window shows its own
   conversation only, since events go to the window that started it.
9. Switching tab or chat doesn't stop it. Deleting the chat, or signing out, does.
10. Page media holds it through `installMediaHold`, which now tells both modes.
11. `TakingTurns` shows one toast: "Your speakers echo, so Haruspex listens after it speaks."
12. The item and shortcut show when `import.meta.env.DEV || settings.voiceConversationPreview`.
    The setting has no control in Settings and is `false` by default. The shortcut joins
    `src/lib/shortcuts.ts` and the guide in phase 14, when users can see it.
13. `conversationReadAll` is `false` by default, and its control comes in phase 13. When it is on, core
    ends a spoken turn's prompt with a second wording in place of phase 06's: "The user is talking to
    you and hears your whole reply read aloud. They may not be able to see the screen. Answer in
    plain spoken sentences, the result first, and keep it short unless they ask for more. No
    headings, lists, tables, links or markdown. Never say that something is on screen. When the answer
    needs code, say in words what it does. Before a tool call that takes a while, say in a few
    words what you are about to do. If you didn't catch something, ask." Core reads the setting
    itself, so a request still says only `spoken: true`. The default wording stays as it is.

## Build gate
`npm run check`, `lint`, `format:check`, `test`; `cargo test --workspace`;
`./scripts/export-ipc-types.sh` with no drift. The PR gets the `no-docs` label: nothing shows in
a release build.

## Test plan
- Controller, with fake io and target: a full exchange; barge-in, with the old reply still
  streaming and none of it spoken after; a failed start and a lost device; three failed
  transcriptions turn it off, and one over a reply lets the reply carry on; a steered
  turn that answers in plain text is spoken; a reply after a typed message
  stays silent; a missed stretch says where the answer is, once, also when the turn has ended
  meanwhile, and says nothing when no reply was awaited; `steered` that comes before `send` returns; a second utterance while working steers; stop during each state cleans up.
- With `conversationReadAll` on, a table and a list are spoken; the prompt ends with the second wording on
  all four surfaces, and an unspoken turn's is unchanged. One user's choice doesn't change another's.
- By API against Tim's usual model: "compare three laptops" with it on never mentions the screen, and is
  understood without looking. Put the reply in the PR.
- `MicButton`: the menu, exclusivity with constant listening, the click after `TakingTurns`.
- `voiceCapture`: push-to-talk and Shift+F2 do nothing during a conversation.
- By hand in a dev build: ask, be answered, interrupt, change tab mid-answer, turn it off.
- Measure from the end of speech to the first sound over ten questions with thinking off, and
  put the median in the PR. The target is under 2 s.

## Commit
`feat(voice): add spoken conversation to chat, behind a preview setting`

## Rollback
Revert the commit, or leave the setting off: nothing shows without it.
