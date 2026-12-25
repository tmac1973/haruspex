# Phase 09 — A mic in the notebook chat

**Depends on:** nothing · **Enables:** 10

## Goal
The notebook chat panel gets the mic button the other composers have, with push-to-talk and
constant listening, and takes a message while its agent is working. It is useful by itself and
can merge at any time.

## Files touched
- `src/lib/components/notebooks/NotebookChatPanel.svelte`: `MicButton`, dictation target, steering.
- `src/lib/notebooks/notebookChat.svelte.ts` and test: `steerNotebookChat`.
- `src/lib/audio/voiceCapture.svelte.ts`: `DictationSurface` gains `notebook`.
- `src/routes/+layout.svelte`: F2, Shift+F2 and F3 in the Notebooks tab.
- `src/lib/shortcuts.ts` stays as it is: its wording already covers any tab.
- `docs/guide/voice.md`, `docs/guide/notebook-agents.md`: say that the panel has a mic.
- `docs/showcase/notebooks.md`: a card, "Talk to a notebook".
- `e2e/ui/notebooks.spec.ts`: the button shows and sends.

## Steps
1. `steerNotebookChat(id, text)` calls `rpc.chat_steer_turn({ conversationId: 'notebook-<id>' })`
   and adds the message to the panel's thread. Refused means the turn has just ended: send it as
   a new message. The panel's text box and Send use it while a turn runs, as Chat does.
2. Put `MicButton` beside the text box with `surface="notebook"`, `contextKey={notebookId}` and a
   `DictationTarget` over `draft`. Its `send` returns false while documents are being read.
3. Extend the layout's `hotkeyTab()` cases to `notebooks`. F2 in the Notebooks tab sends to the open notebook's chat. Shift+F2 dictates into the panel.
   Both open the panel first when it is hidden. With no notebook open, they show the
   toast "Open a notebook to talk to its agent".
4. `hotkeySessionId('notebooks')` in `+layout.svelte` returns the open notebook's id, so constant listening stops
   when you change notebook.
5. F3 in that tab reads the panel's last answer.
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
- A narrow panel (240 px) still fits the box, the mic and Send.

## Commit
`feat(notebooks): add the mic button to the notebook chat`

## Rollback
Revert the commit. Saved chats are unaffected.
