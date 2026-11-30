# Phase 06 — Shell & Notebooks Tab Checkpoint & Composer Unlock Integration

**Depends on:** Phase 02, Phase 03, Phase 04 · **Enables:** nothing

## Goal

Wire the shared `CheckpointGate` and `CheckpointBar.svelte` into the remaining two interactive tabs — Shell and Notebooks — and unlock each tab's main composer while paused at a checkpoint so users get the exact same **Continue / Keep going / Wrap up / steer-from-composer** experience across all four interactive surfaces while keeping remote peer notebook turns cleanly on hard wrap-up.

## Files touched

- `src/lib/shell/runShellTurn.ts` — Add optional `onCheckpoint` and `onSteering` to `ShellTurnOptions` and forward them to `runTurnCore` → `runAgentLoop` (`runTurnCore` already accepts both via `TurnLoopOptions`).
- `src/lib/stores/shell.svelte.ts` — Add reactive `checkpoint = $state<CheckpointEvent | null>(null)`, `liveSteering = $state<SteeringMessage[]>([])`, and `CheckpointGate` to `ShellSession`; expose `resolveCheckpoint(decision)`; wire `onCheckpoint` and `onSteering` in `submitShell` (recording live steering for immediate display and preserving delivered steering messages in `recordAssistantTurn`); cancel/clear the gate and `liveSteering` on abort/`finally`.
- `src/lib/components/shell/ChatSidebar.svelte` — Render `<CheckpointBar>` and delivered `liveSteering` chips in the live turn area, unlock the `<textarea>` and Send button while `session.checkpoint !== null` (with paused placeholder), and route non-empty `doSend` submissions to `session.resolveCheckpoint({ action: 'continue', steering: { text, images } })`.
- `src/lib/stores/shell.test.ts` — Add tests for Shell checkpoint pause, button resolution, live + persisted steering delivery, empty-send no-op, and abort cleanup.
- `src/lib/components/settings/ShellSection.svelte` — Update `<p class="help">` to: `'When off, the agent runs until finished (pausing only if stuck). When on, it pauses at this step count to ask whether to continue or wrap up.'`
- `src/lib/agent/runEphemeralTurn.ts` — Add optional `onCheckpoint` and `onSteering` to `EphemeralTurnOptions` and forward them to `runTurnCore` → `runAgentLoop`.
- `src/lib/notebooks/notebookChat.svelte.ts` — Add `checkpoint: CheckpointEvent | null` and internal `gate: CheckpointGate` to per-notebook `ChatState`, export `resolveNotebookCheckpoint(notebookId, decision)`, pass `onCheckpoint` (only when `!opts?.remote`) and `onSteering` (persisting and appending delivered steering user messages to `s.messages` and SQLite) into `runEphemeralTurn`, and clear/cancel the gate on `stopNotebookChat` and `finally`.
- `src/lib/notebooks/notebookChat.test.ts` — Add tests for Notebooks checkpoint pause, resolution, steering persistence in `s.messages` + DB, remote-turn omission of `onCheckpoint`, and `stopNotebookChat` cleanup.
- `src/lib/components/notebooks/NotebookChatPanel.svelte` — Render `<CheckpointBar>` when `!peer && chat.checkpoint` is set, allow sending from `<div class="composer">` (via Enter or the Send button shown alongside Stop) while `!peer && chat.checkpoint` is active, and route non-empty `send()` to `resolveNotebookCheckpoint`.
- `src/lib/components/settings/NotebooksSection.svelte` — Update `<p class="help">` to: `'When off, the agent runs until finished (pausing only if stuck). When on, it pauses at this step count to ask whether to continue or wrap up.'`

## Steps

1. **Thread `onCheckpoint` and `onSteering` through `src/lib/shell/runShellTurn.ts`**:
   - Import `type CheckpointDecision`, `type CheckpointEvent`, `type SteeringMessage` from `#lib/agent/loop.ts`.
   - Add `onCheckpoint?: (event: CheckpointEvent) => Promise<CheckpointDecision>` and `onSteering?: (steers: SteeringMessage[]) => void` to `ShellTurnOptions`.
   - Forward both in `drive()` to `runTurnCore({ ..., onCheckpoint: options.onCheckpoint, onSteering: options.onSteering }, ...)`.
2. **Integrate `CheckpointGate` and steering display/persistence in `src/lib/stores/shell.svelte.ts`**:
   - Add `checkpoint = $state<CheckpointEvent | null>(null)`, `liveSteering = $state<SteeringMessage[]>([])`, and `private checkpointGate = new CheckpointGate((e) => (this.checkpoint = e))` on `ShellSession`.
   - Add `resolveCheckpoint = (decision: CheckpointDecision): void => { this.checkpointGate.resolve(decision); };`.
   - In `submitShell`:
     - Track `const steered = new Set<ChatMessage>();` (matching `runCodeTurn.ts`).
     - Pass `onCheckpoint: (event) => this.checkpointGate.prompt(event, signal)` and `onSteering: (steers) => { for (const m of added.slice(-steers.length)) steered.add(m); this.liveSteering = [...this.liveSteering, ...steers]; }` into `runShellTurn`.
     - In `recordAssistantTurn`, include `steered.has(m)` in the kept `added` slice (`m.role === 'tool' || (m.role === 'assistant' && m.tool_calls) || steered.has(m)`) so checkpoint steering messages stay in chronological order in `this.messages` once the turn commits.
     - Call `this.checkpointGate.cancel()` and clear `this.liveSteering = []` in `cancel()` and `finally` of `submitShell`.
3. **Update `src/lib/components/shell/ChatSidebar.svelte` and `ShellSection.svelte`**:
   - In `ChatSidebar.svelte`:
     - Import `CheckpointBar` from `#lib/components/CheckpointBar.svelte`.
     - Derive `const checkpoint = $derived(session.checkpoint);`.
     - Inside the live turn area (while `submitting`), render delivered steering messages **independently of `checkpoint`** (since `checkpoint` clears to `null` as soon as the user resumes), followed by `<CheckpointBar>` when `checkpoint` is active:
       ```svelte
       {#if session.liveSteering.length > 0}
       	{#each session.liveSteering as steer, i (i)}
       		<div class="msg user live-steering">
       			{#if steer.text.trim()}
       				<p>{steer.text}</p>
       			{/if}
       			{#if steer.images?.length}
       				<p class="attachment-note">
       					📎 {steer.images.length} {steer.images.length === 1 ? 'image' : 'images'}
       				</p>
       			{/if}
       		</div>
       	{/each}
       {/if}
       {#if checkpoint}
       	<CheckpointBar
       		event={checkpoint}
       		onContinue={() => session.resolveCheckpoint({ action: 'continue' })}
       		onUnlimited={() => session.resolveCheckpoint({ action: 'unlimited' })}
       		onWrapUp={() => session.resolveCheckpoint({ action: 'wrap_up' })}
       	/>
       {/if}
       ```
     - In `<footer class="composer">`:
       - Change `<textarea>` `disabled={submitting}` to `disabled={submitting && !checkpoint}`.
       - Change placeholder to `'Guide the agent and resume…'` when `checkpoint` is non-null.
       - Keep the Send button enabled while `checkpoint` is active and there is text or pending images (alongside the Stop button so the user can either steer or cancel).
     - In `doSend()`: run the existing empty-input guard (`if (!text && images.length === 0) return;`) **first**, then if `session.checkpoint !== null`, call `session.resolveCheckpoint({ action: 'continue', steering: { text, images } })`, clear `composerText` and `pendingImages`, and return without calling `session.submitChatMessage`.
   - In `src/lib/components/settings/ShellSection.svelte`, update `<p class="help">` to: `'When off, the agent runs until finished (pausing only if stuck). When on, it pauses at this step count to ask whether to continue or wrap up.'`
4. **Thread `onCheckpoint` and `onSteering` through `src/lib/agent/runEphemeralTurn.ts`**:
   - Add optional `onCheckpoint?: (event: CheckpointEvent) => Promise<CheckpointDecision>` and `onSteering?: (steers: SteeringMessage[]) => void` to `EphemeralTurnOptions`.
   - Forward both to `runTurnCore(...)`. (All background jobs and remote callers omit `onCheckpoint`, so they stay strictly hard-capped.)
5. **Integrate `CheckpointGate` in `src/lib/notebooks/notebookChat.svelte.ts`**:
   - Add `checkpoint: CheckpointEvent | null` and internal `gate: CheckpointGate` to `ChatState` (initialized with `checkpoint: null`).
   - Export `resolveNotebookCheckpoint(notebookId: string, decision: CheckpointDecision): void` calling `chats[notebookId]?.gate.resolve(decision)`.
   - In `sendNotebookChat(notebookId, text, opts)`:
     - Pass `onCheckpoint: opts?.remote ? undefined : (event) => s.gate.prompt(event, abort.signal)` into `runEphemeralTurn` (so remote peer notebook chat never hangs waiting for a local click on the host).
     - Pass `onSteering: (steers) => { for (const m of steers) { s.messages = [...s.messages, { role: 'user', content: m.text }]; void dbSaveMessage(conversationId, { role: 'user', content: m.text }); } }` so checkpoint steering appears immediately in the Notebook chat log and persists to SQLite.
     - Call `s.gate.cancel()` in `stopNotebookChat` and in `finally`.
6. **Update `src/lib/components/notebooks/NotebookChatPanel.svelte` and `NotebooksSection.svelte`**:
   - In `NotebookChatPanel.svelte`:
     - Import `CheckpointBar` from `#lib/components/CheckpointBar.svelte` and `resolveNotebookCheckpoint` from `#lib/notebooks/notebookChat.svelte.ts`.
     - In `<div class="log">`, render `<CheckpointBar>` right under the live `chat.busy` assistant block when `!peer && chat.checkpoint` is set:
       ```svelte
       {#if !peer && chat.checkpoint}
       	<CheckpointBar
       		event={chat.checkpoint}
       		onContinue={() => resolveNotebookCheckpoint(notebookId, { action: 'continue' })}
       		onUnlimited={() => resolveNotebookCheckpoint(notebookId, { action: 'unlimited' })}
       		onWrapUp={() => resolveNotebookCheckpoint(notebookId, { action: 'wrap_up' })}
       	/>
       {/if}
       ```
     - In `send()`:
       - Keep the empty-input guard (`if (!text && docs.length === 0) return;`) **first**.
       - If `!peer && chat.checkpoint`: build `message`, clear `draft` and `docs`, call `resolveNotebookCheckpoint(notebookId, { action: 'continue', steering: { text: message } })`, and return.
       - Otherwise keep `if (chat.busy) return;` before sending a normal turn.
     - In `<div class="composer">`:
       - The `<textarea>` already has no `disabled` attribute and its `onkeydown` calls `send()` on Enter (without Shift), so Enter automatically resolves the active checkpoint when `!peer && chat.checkpoint` is set and remains a no-op during normal `chat.busy`.
       - Switch the textarea placeholder to `'Guide the agent and resume…'` when `!peer && chat.checkpoint` is active.
       - When `chat.busy && !peer && chat.checkpoint`, render a `Send` button (disabled when `(!draft.trim() && docs.length === 0) || reading > 0`) alongside the `Stop` button so the user can either steer or cancel.
   - In `src/lib/components/settings/NotebooksSection.svelte`, update `<p class="help">` to: `'When off, the agent runs until finished (pausing only if stuck). When on, it pauses at this step count to ask whether to continue or wrap up.'`
7. **Write tests**:
   - Extend `src/lib/stores/shell.test.ts` covering checkpoint pause, Continue/Unlimited/Wrap up, live + persisted steering retention in `this.messages`, empty-send no-op, and cancel cleanup.
   - Extend `src/lib/notebooks/notebookChat.test.ts` covering checkpoint pause, resolution, steering persistence in `s.messages` + `dbSaveMessage`, remote turn omitting `onCheckpoint`, and `stopNotebookChat` cleanup.

## Build gate

Run `make check` (`npm run lint`, `npm run format:check`, `npm run check`, `npm run test`, `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`). All checks must pass with zero warnings.

## Test plan

- `npx vitest run src/lib/stores/shell.test.ts src/lib/shell/runShellTurn.test.ts src/lib/agent/runEphemeralTurn.test.ts src/lib/notebooks/notebookChat.test.ts`
- Manual check in dev UI (`make dev`):
  1. Enable Settings → Shell → Limit steps per turn at `5`; trigger a Shell assistant turn, verify `<CheckpointBar>` appears and the Shell composer unlocks to allow typing a steering message (appearing immediately and persisting after commit).
  2. Run a Notebook chat turn with a low step limit (`5`); verify `<CheckpointBar>` appears, Enter and Send work while paused alongside Stop, and steering text persists in the notebook chat history after reload.
  3. Confirm a remote peer notebook chat (`peer` set / `notebooks.chat.send`) does not show local checkpoint controls or pause on the host.

## Commit

```
feat(shell,notebooks): wire mid-turn checkpoints and composer unlock
```

## Rollback

Revert this phase's commit with `git revert`. Code (Phase 04), Chat (Phase 05), Settings (Phase 03), and the loop protocol (Phases 01–02) continue working independently; Shell and Notebooks simply revert to hard wrap-up when their limits are hit.
