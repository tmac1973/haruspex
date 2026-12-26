# Phase 09 — A mic in the notebook chat

**Depends on:** nothing · **Enables:** 10

## Goal
The notebook chat panel gets the mic button the other composers have, with push-to-talk and
constant listening, and takes a message while its agent is working. It is useful by itself and
can merge at any time.

## Files touched
- `src/lib/components/notebooks/NotebookChatPanel.svelte` and test: `MicButton`, dictation target,
  steering.
- `src/lib/notebooks/notebookChat.svelte.ts` and test: `steerNotebookChat`.
- `src/lib/notebooks/chatPanel.svelte.ts` (new) and test, `NotebooksTab.svelte`: whether the panel is open
  and whose chat it shows, which the tab kept to itself. The layout's keys need both.
- `src/lib/notebooks/droppedFiles.ts` and test: take a message's documents out of it again.
- `src/lib/audio/voiceCapture.svelte.ts`, `MicButton.svelte`: `DictationSurface` gains `notebook`, and
  `sayInto` gives what F2 heard to a mounted composer.
- `src/routes/+layout.svelte`: F2, Shift+F2 and F3 in the Notebooks tab.
- `src/lib/shortcuts.ts` stays as it is: its wording already covers any tab.
- `docs/guide/voice.md`, `docs/guide/notebook-agents.md`: say that the panel has a mic.
- `docs/showcase/notebooks.md`: a card, "Talk to a notebook". `music-voice.md`: its two voice cards name
  the tab.
- `e2e/ui/notebooks.spec.ts`: the button shows and sends. `src/lib/e2e/`: mocks for it.

## Steps
1. `steerNotebookChat(id, text)` calls `rpc.chat_steer_turn({ conversationId: 'notebook-<id>' })`
   and adds the message to the panel's thread. Refused means the turn has just ended: send it as
   a new message. The panel's text box and Send use it while a turn runs, as Chat does.
   - Core refuses words for a turn it has not begun too, so it is asked only once it has the turn.
   - Core also takes words while a turn's last model call runs, and gives them to no call. Nobody can
     tell that from a refusal, so they are the next message too. This differs from Chat, where a typed one
     goes back to the box. When the turn failed or was stopped, they go back to the box here as well.
   - Until the turn takes it, the message has a dashed border. Core saves only the turn's first message and
     its answer, so the window saves a steering message once the turn has taken it.
   - At a checkpoint the message is the guidance to go on, as before, and now shows in the thread.
2. Put `MicButton` beside the text box with `surface="notebook"`, `contextKey={notebookId}` and a
   `DictationTarget` over `draft`. Its `send` returns false while documents are being read.
3. Extend the layout's `hotkeyTab()` cases to `notebooks`. F2 in the Notebooks tab sends to the open notebook's chat. Shift+F2 dictates into the panel.
   Both open the panel first when it is hidden. With no notebook open, they show the
   toast "Open a notebook to talk to its agent". F2 goes through the panel, as its button does, so
   documents dropped there go with the words. Words that can't be sent yet stay in the box.
   During a conversation both do nothing.
4. `hotkeySessionId('notebooks')` in `+layout.svelte` returns the open notebook's id, so constant listening stops
   when you change notebook.
5. F3 in that tab reads the panel's last answer, also while the panel is hidden.
6. For another computer's notebook (`peer`), push-to-talk and constant listening work, since they
   only fill and send the box. Steering is off there, as now.
7. `docs/guide/notebooks.md` is 5 995 bytes and must not grow, so the text goes in `voice.md` and
   `notebook-agents.md`.

## Build gate
`npm run check`, `lint`, `format:check`, `test`, `npm run e2e:ui`,
`node scripts/build-showcase.mjs`. The Guide check passes without a label.

## Test plan
- Steering a running notebook turn reaches core, and a refused one is sent as a new message.
- Push-to-talk sends, dictation fills `draft`, "send it" sends, and changing notebook stops it.
- A message that a turn never took is the next one, or back in the box after Stop or a failure.
- A narrow panel (240 px) still fits the box, the mic and Send, and Stop beside them.

## Commit
`feat(notebooks): add the mic button to the notebook chat`

## Rollback
Revert the commit. Saved chats are unaffected.
