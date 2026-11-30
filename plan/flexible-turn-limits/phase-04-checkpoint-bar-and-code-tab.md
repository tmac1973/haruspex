# Phase 04 — Shared `CheckpointBar`, `CheckpointGate` & Code Tab Integration

**Depends on:** Phase 02, Phase 03 · **Enables:** Phase 05 (Chat tab), Phase 06 (Shell & Notebooks tabs)

## Goal

Build the reusable checkpoint pause/resume infrastructure (`CheckpointGate` promise gate and `CheckpointBar.svelte` inline UI component) and wire it end-to-end into the Code tab, including resolving an active checkpoint directly from `CodeComposer` when the user types a steering message while paused.

## Files touched

- `src/lib/agent/loop/checkpointGate.ts` *(new)* — Pure TypeScript `CheckpointGate` helper managing a single pending checkpoint promise (`prompt(event, signal)`, `resolve(decision)`, `cancel()`), invoking an `onChange(event | null)` callback so any Svelte store can mirror it into `$state`.
- `src/lib/agent/loop/checkpointGate.test.ts` *(new)* — Unit tests for resolve, double-resolve no-op, superseded-prompt cancellation, abort rejection, and `cancel()` cleanup.
- `src/lib/components/CheckpointBar.svelte` *(new)* — Shared inline checkpoint banner displaying step-limit or stuckness details, a hint that typing in the composer resumes with guidance, and action buttons (`Continue (+N)` using `event.stepIncrement`, `Keep going (no limit)` on `step_limit`, `Wrap up now`).
- `src/lib/components/CheckpointBar.test.ts` *(new)* — Component tests verifying rendered copy and button callbacks for both `step_limit` (including multi-pause `stepIncrement` vs. `stepBudget`) and `stuck` (`repeated_tool`, `ping_pong`, `error_streak`) events.
- `src/lib/code/runCodeTurn.ts` — Add optional `onCheckpoint?: (event: CheckpointEvent) => Promise<CheckpointDecision>` to `CodeTurnOptions` and forward it to `runAgentLoop` only when `!o.remote`.
- `src/lib/code/sessionView.ts` — Add `readonly checkpoint: CheckpointEvent | null` and `resolveCheckpoint: (decision: CheckpointDecision) => void` to `CodeSessionView`.
- `src/lib/peers/remoteCodeSession.svelte.ts` — Implement `get checkpoint(): CheckpointEvent | null { return null; }` and no-op `resolveCheckpoint()` on `RemoteCodeSession`.
- `src/lib/stores/code.svelte.ts` — Track `checkpoint = $state<CheckpointEvent | null>(null)` and a `CheckpointGate` on `CodeSession`; wire `onCheckpoint` in `runTurn`, cancel/clear the gate in `stop()` and `finally`, expose `resolveCheckpoint(decision)`, and in `send(text, images)` intercept non-empty input when `this.checkpoint !== null` to resolve with `{ action: 'continue', steering: { text, images } }`.
- `src/lib/stores/code.test.ts` — Add tests for CodeSession checkpoint pause, button resolution, composer steering resolution, empty-send no-op, wrap-up clean completion (`messageStops` empty), and `stop()` cleanup.
- `src/lib/components/code/CodeTranscript.svelte` — Render `<CheckpointBar>` in the live turn region when `session.checkpoint` is non-null.
- `src/lib/components/code/CodeComposer.svelte` — Show a paused placeholder (`'Guide the agent and resume…'`) when `session.checkpoint !== null` (composer already stays enabled while busy and routes through `session.send`).
- `src/lib/components/settings/CodeSection.svelte` — Update `<p class="help">` to reflect Code's interactive pause-and-ask behavior: `'When off, the agent runs until finished (pausing only if stuck). When on, it pauses at this step count to ask whether to continue or wrap up.'`

## Steps

1. **Create `src/lib/agent/loop/checkpointGate.ts`**:
   - Keep free of Svelte runes and store imports (respecting the architecture boundary).
   - Implement `CheckpointGate`:
     - Constructor takes `onChange: (event: CheckpointEvent | null) => void`.
     - `prompt(event: CheckpointEvent, signal?: AbortSignal): Promise<CheckpointDecision>`:
       - Reject immediately with `new DOMException('Aborted', 'AbortError')` if `signal?.aborted`.
       - If another prompt is already pending, call `this.cancel()` first so no orphaned promise leaks.
       - Call `onChange(event)`, store resolver/rejector, attach a `{ once: true }` abort listener on `signal` that clears state (`onChange(null)`) and rejects with `AbortError`.
     - `resolve(decision: CheckpointDecision): boolean`:
       - If no pending promise, return `false`.
       - Clean up abort listener, clear pending state, call `onChange(null)`, invoke resolver with `decision`, return `true`.
     - `cancel(): void`:
       - If pending, clean up abort listener, clear state, call `onChange(null)`, reject with `AbortError`.
2. **Create `src/lib/components/CheckpointBar.svelte`**:
   - Props:
     - `event: CheckpointEvent`
     - `onContinue: () => void`
     - `onUnlimited?: () => void`
     - `onWrapUp: () => void`
   - Derived heading & subtitle:
     - When `event.kind === 'step_limit'`: `` `Paused at ${event.stepsTaken} steps — still working. Send a message below to steer, or choose how to proceed.` ``
     - When `event.kind === 'stuck'`: `` `Paused — ${event.detail}. Send a message below to guide the agent, or choose how to proceed.` ``
   - Action buttons:
     - Primary button: `` event.kind === 'step_limit' ? `Continue (+${event.stepIncrement})` : 'Continue' `` → `onContinue()`.
     - Secondary button (only when `event.kind === 'step_limit'` and `onUnlimited` is provided): `Keep going (no limit)` → `onUnlimited()`.
     - Secondary button: `Wrap up now` → `onWrapUp()`.
   - Match Haruspex's existing `StopIndicator.svelte` visual language (`border`, `border-left: 3px solid var(--accent)`, `var(--bg-secondary)`, `role="status"`).
3. **Wire `onCheckpoint` into `src/lib/code/runCodeTurn.ts`**:
   - Import `type CheckpointDecision`, `type CheckpointEvent` from `#lib/agent/loop.ts`.
   - Add `onCheckpoint?: (event: CheckpointEvent) => Promise<CheckpointDecision>` to `CodeTurnOptions`.
   - In `runAgentLoop({ ... })`, pass `onCheckpoint: o.remote ? undefined : o.onCheckpoint` so remote Code turns always fall back to hard wrap-up.
4. **Update `CodeSessionView`, `RemoteCodeSession`, and `CodeSession`**:
   - In `src/lib/code/sessionView.ts`: add `readonly checkpoint: CheckpointEvent | null` and `resolveCheckpoint: (decision: CheckpointDecision) => void`.
   - In `src/lib/peers/remoteCodeSession.svelte.ts`: add `get checkpoint(): CheckpointEvent | null { return null; }` and `resolveCheckpoint(): void {}`.
   - In `src/lib/stores/code.svelte.ts`:
     - Add `checkpoint = $state<CheckpointEvent | null>(null)` and `private checkpointGate = new CheckpointGate((e) => (this.checkpoint = e))`.
     - Add `resolveCheckpoint = (decision: CheckpointDecision): void => { this.checkpointGate.resolve(decision); };`.
     - In `runTurn`: pass `onCheckpoint: (event) => this.checkpointGate.prompt(event, signal)` to `runCodeTurn`.
     - In `stop()` and `finally` of `runTurn`: call `this.checkpointGate.cancel()` so no stale banner can survive cancellation or errors.
     - In `send(text, images)`: run the existing empty-input guard (`if (!text.trim() && (images?.length ?? 0) === 0) return;`) **first**, then check `if (this.checkpoint)`: call `this.checkpointGate.resolve({ action: 'continue', steering: { text, images } })` and return immediately.
5. **Render `<CheckpointBar>`, paused placeholder, and updated Code Settings help copy**:
   - In `src/lib/components/code/CodeTranscript.svelte`, inside the live turn section (above the inline status/error banners), render:
     ```svelte
     {#if session.checkpoint}
     	<CheckpointBar
     		event={session.checkpoint}
     		onContinue={() => session.resolveCheckpoint({ action: 'continue' })}
     		onUnlimited={() => session.resolveCheckpoint({ action: 'unlimited' })}
     		onWrapUp={() => session.resolveCheckpoint({ action: 'wrap_up' })}
     	/>
     {/if}
     ```
   - In `src/lib/components/code/CodeComposer.svelte`, switch the textarea placeholder to `'Guide the agent and resume…'` when `session.checkpoint !== null` (composer already stays enabled while busy and routes through `session.send`).
   - In `src/lib/components/settings/CodeSection.svelte`, update `<p class="help">` to: `'When off, the agent runs until finished (pausing only if stuck). When on, it pauses at this step count to ask whether to continue or wrap up.'`
6. **Write tests**:
   - `src/lib/agent/loop/checkpointGate.test.ts` for gate lifecycle including superseded-prompt rejection.
   - `src/lib/components/CheckpointBar.test.ts` (using `@testing-library/svelte`) testing both `step_limit` (`stepIncrement` shown on button) and `stuck` layouts and all button callbacks.
   - Extend `src/lib/stores/code.test.ts` for pausing at step limit, resuming via button, ignoring empty `send()` while paused, resuming via non-empty `session.send` steering, wrapping up with `stopReason: 'complete'` producing no `messageStops` entry, and clearing on `stop()`.

## Build gate

Run `make check` (`npm run lint`, `npm run format:check`, `npm run check`, `npm run test`, `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`). All checks must pass with zero warnings.

## Test plan

- `npx vitest run src/lib/agent/loop/checkpointGate.test.ts src/lib/components/CheckpointBar.test.ts src/lib/stores/code.test.ts`
- Manual check in dev UI (`make dev`):
  1. Enable Settings → Code → Limit steps per task at `5`.
  2. Start a multi-file Code task; verify `<CheckpointBar>` appears at step 5 (`Continue (+5)`) without forcing a wrap-up summary, and after continuing, pause #2 at step 10 still shows `Continue (+5)`.
  3. Test **Keep going (no limit)**, typing in the composer to steer and resume, and **Wrap up now** (confirming no `StopIndicator` appears under the user-requested wrap-up).

## Commit

```
feat(code): add shared CheckpointBar and mid-turn checkpoints to Code tab
```

## Rollback

Revert this phase's commit with `git revert`. Phases 01–03 remain intact (Code falls back cleanly to unlimited + stuckness hard-stop when no `onCheckpoint` handler is wired).
