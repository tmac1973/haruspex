# Phase 05 — Chat Tab Checkpoint & Composer Steering Integration

**Depends on:** Phase 02, Phase 03, Phase 04 · **Enables:** nothing

## Goal

Wire the shared `CheckpointGate` and `CheckpointBar.svelte` into the Chat tab so local Chat and Deep Research turns pause cleanly at step-limit and stuckness checkpoints instead of forcing premature wrap-ups, while letting the user resume via buttons or by typing a steering message directly in the Chat composer. Remote peer chats (`RemoteChatSource`) remain safely unaffected.

## Files touched

- `src/lib/stores/chatRun.svelte.ts` — Add reactive `checkpoint: CheckpointEvent | null`, `awaitCheckpoint(event, signal)`, and `resolveCheckpoint(decision)` backed by `CheckpointGate`; cancel/clear the gate in `cancel()` and `end()`.
- `src/lib/stores/chatRun.test.ts` — Add tests for `ChatRun` checkpoint pause, resolve, cancel, and end cleanup.
- `src/lib/chat/source.ts` — Add `resolveCheckpoint: (decision: CheckpointDecision) => void` to `ChatSource` (`ChatSource['activeRun']` is already typed as `ReturnType<typeof Store.getActiveRun>`, i.e., `ChatRun | null`, so `source.activeRun?.checkpoint` is exposed automatically).
- `src/lib/peers/remoteChat.svelte.ts` — Add no-op `resolveCheckpoint(): void {}` to `RemoteChatSource` (its `activeRun` already returns `null`).
- `src/lib/stores/chat.svelte.ts` — Pass `onCheckpoint: (event) => run.awaitCheckpoint(event, signal)` into `runAgentLoop` inside `runCurrentTurn` (local turns only); intercept non-empty input in `sendMessageTo` when `run.checkpoint !== null` so sending from the composer resolves the checkpoint with `{ action: 'continue', steering: { text, images } }`; export `resolveCheckpoint` and wire it on `localChatSource`.
- `src/lib/stores/chat.test.ts` — Add tests verifying composer-steering resolution while paused, empty-send no-op, clean wrap-up completion (`messageStops` empty), and cancel cleanup.
- `src/lib/components/ChatView.svelte` — Render `<CheckpointBar>` when `source.activeRun?.checkpoint` is non-null, and update the composer placeholder to `'Guide the agent and resume…'` while paused.
- `src/lib/components/settings/ChatSection.svelte` — Update `<p class="help">` to reflect Chat's interactive pause-and-ask behavior: `'When off, the agent runs until finished (pausing only if stuck). When on, it pauses at this step count to ask whether to continue or wrap up (Deep Research uses at least 25).'`

## Steps

1. **Extend `ChatRun` in `src/lib/stores/chatRun.svelte.ts`**:
   - Import `CheckpointGate` from `#lib/agent/loop/checkpointGate.ts` and `type CheckpointDecision`, `type CheckpointEvent` from `#lib/agent/loop.ts`.
   - Add `checkpoint = $state<CheckpointEvent | null>(null);` and `private checkpointGate = new CheckpointGate((e) => (this.checkpoint = e));`.
   - Add `awaitCheckpoint(event: CheckpointEvent, signal?: AbortSignal): Promise<CheckpointDecision>` delegating to `this.checkpointGate.prompt(event, signal)`.
   - Add `resolveCheckpoint(decision: CheckpointDecision): boolean` delegating to `this.checkpointGate.resolve(decision)`.
   - Call `this.checkpointGate.cancel()` in both `cancel()` and `end()` so aborting or finishing a turn never leaves a dangling checkpoint banner.
2. **Expose `resolveCheckpoint` on `ChatSource` and `RemoteChatSource`**:
   - In `src/lib/chat/source.ts`, add `resolveCheckpoint: (decision: CheckpointDecision) => void;` to `ChatSource`. (`activeRun` on `ChatSource` is already `ReturnType<typeof Store.getActiveRun>` = `ChatRun | null`, so `source.activeRun?.checkpoint` requires no separate field.)
   - In `src/lib/peers/remoteChat.svelte.ts`, add `resolveCheckpoint(): void {}` on `RemoteChatSource`.
3. **Wire checkpoints and composer steering in `src/lib/stores/chat.svelte.ts`**:
   - Export `resolveCheckpoint(decision: CheckpointDecision, conversationId = activeConversationId): void` which looks up the conversation's `ChatRun` and calls `run.resolveCheckpoint(decision)`.
   - Wire `resolveCheckpoint: (decision) => resolveCheckpoint(decision)` on `localChatSource`.
   - In `runCurrentTurn`, pass `onCheckpoint: (event) => run.awaitCheckpoint(event, signal)` to `runAgentLoop` (remote web guest turns run through `src/lib/remote/driver.ts` → `runEphemeralTurn` without `onCheckpoint` and stay on hard wrap-up).
   - In `sendMessageTo(conversationId, text, images, ...)`: keep the existing empty-input guard (`!text.trim() && (images?.length ?? 0) === 0`) **first**, then when `run.generating && run.checkpoint !== null`, resolve the checkpoint directly with `run.resolveCheckpoint({ action: 'continue', steering: { text, images } })` and return `true` (instead of pushing onto `run.steer(...)`, which would sit queued while the loop stays paused).
   - Confirm `commitMessage` already skips recording `messageStops[idx]` when `stopReason === 'complete'`, so clicking **Wrap up now** produces a clean reply with no `StopIndicator`.
4. **Render `<CheckpointBar>` in `src/lib/components/ChatView.svelte` and update `ChatSection.svelte` help copy**:
   - In `ChatView.svelte`:
     - Import `CheckpointBar` from `#lib/components/CheckpointBar.svelte`.
     - Derive `const activeCheckpoint = $derived(source.activeRun?.checkpoint ?? null);`.
     - In the live turn area (just below the live streaming / `ThinkingIndicator` block, before `role="status"` banners), render:
       ```svelte
       {#if activeCheckpoint}
       	<CheckpointBar
       		event={activeCheckpoint}
       		onContinue={() => source.resolveCheckpoint({ action: 'continue' })}
       		onUnlimited={() => source.resolveCheckpoint({ action: 'unlimited' })}
       		onWrapUp={() => source.resolveCheckpoint({ action: 'wrap_up' })}
       	/>
       {/if}
       ```
     - In `<div class="input-area">`, when `activeCheckpoint !== null`, show `'Guide the agent and resume…'` as the textarea placeholder (the Chat composer already stays enabled for steering during `isGenerating`, and `doSend` calls `source.sendMessage`, which resolves the checkpoint).
   - In `src/lib/components/settings/ChatSection.svelte`, update `<p class="help">` to: `'When off, the agent runs until finished (pausing only if stuck). When on, it pauses at this step count to ask whether to continue or wrap up (Deep Research uses at least 25).'`
5. **Write tests**:
   - Extend `src/lib/stores/chatRun.test.ts` verifying `awaitCheckpoint`, `resolveCheckpoint`, `cancel`, and `end` lifecycle.
   - Extend `src/lib/stores/chat.test.ts` verifying:
     - Sending a non-empty message while paused resolves the checkpoint with `{ action: 'continue', steering }` instead of queueing to `run.steering`, while empty input is ignored.
     - Clicking **Wrap up now** finishes with `stopReason: 'complete'` and does not populate `conversation.messageStops`.
     - Cancelling while paused aborts cleanly and clears `run.checkpoint`.

## Build gate

Run `make check` (`npm run lint`, `npm run format:check`, `npm run check`, `npm run test`, `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`). All checks must pass with zero warnings.

## Test plan

- `npx vitest run src/lib/stores/chatRun.test.ts src/lib/stores/chat.test.ts`
- Manual check in dev UI (`make dev`):
  1. Run a Chat research turn with default 15-step limit (or set to 5 temporarily); verify `<CheckpointBar>` pauses cleanly at the step limit.
  2. Test **Continue (+N)**, **Keep going (no limit)**, typing a follow-up in the Chat composer while paused to steer and resume, and **Wrap up now**.
  3. Toggle Settings → Chat → Limit steps per turn OFF and run a Deep Research turn; confirm it does not pause at 25 steps.

## Commit

```
feat(chat): wire mid-turn checkpoints and pause-steering into Chat tab
```

## Rollback

Revert this phase's commit with `git revert`. Code tab checkpoints (Phase 04) and Settings (Phase 03) continue working untouched, and Chat reverts cleanly to hard wrap-up when its limit is hit.
