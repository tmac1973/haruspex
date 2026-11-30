# Phase 02 — Unlimited Iterations & Mid-Turn Checkpoint Protocol in `runAgentLoop`

**Depends on:** Phase 01 · **Enables:** Phase 03, Phase 04, Phase 05, Phase 06

## Goal

Extend `runAgentLoop` to support unbounded turns (`maxIterations: null`) and an interactive mid-turn checkpoint callback (`onCheckpoint`) for both step-limit and stuckness pauses. When a caller provides `onCheckpoint`, reaching a step limit or stuckness threshold releases the held inference slot, awaits the user's choice (`continue`, `unlimited`, or `wrap_up`, with optional steering), reacquires the slot, and either resumes cleanly on the next iteration or wraps up as a normal completion (`stopReason: 'complete'`). Callers that omit `onCheckpoint` (jobs, subtasks, remote guests) preserve their exact existing hard wrap-up behavior.

## Files touched

- `src/lib/agent/loop/checkpoint.ts` *(new)* — Checkpoint types (`CheckpointEvent`, `CheckpointDecision`), `UNLIMITED_MAX_FREE_RETRIES = 20`, `STUCK_CONTINUE_NUDGE`, `awaitLoopCheckpoint(...)` (slot release/reacquire + abort race), and step-limit / stuckness checkpoint handlers.
- `src/lib/agent/loop/checkpoint.test.ts` *(new)* — Full loop integration tests for unlimited turns, step-limit checkpoints (`continue`, `unlimited`, `wrap_up`, steering, 2nd pause increment accuracy, abort), stuckness checkpoints (with/without steering, empty steering fallback, stuckness on final step of budget without back-to-back pause), slot release/reacquire order, and non-interactive fallback.
- `src/lib/agent/loop/steeringQueue.ts` — Export `deliverExplicitSteering(ctx, steering, iteration): boolean` reusing `appendSteering` so checkpoint-provided steering goes through the exact same path (`onSteering`, `steeringNote`, `steeringReplyDue`) and reports whether non-empty steering was delivered.
- `src/lib/agent/loop/context.ts` — Change `LoopContext.maxIterations` from `number` to `number | null` (`undefined` still defaults to `8`; explicit `null` stays `null`).
- `src/lib/agent/loop/forcedFinal.ts` — Widen `runMaxIterationsFinalSynthesis`'s `stopReason` parameter to `'max_iterations' | 'forced_stop' | 'complete'` so user-initiated `"Wrap up now"` ends with `stopReason: 'complete'` (no `StopIndicator`).
- `src/lib/agent/loop.ts` — Add `maxIterations?: number | null` and `onCheckpoint?: (event: CheckpointEvent) => Promise<CheckpointDecision>` to `AgentLoopOptions` (re-exporting `CheckpointEvent`, `CheckpointDecision`, and `StuckReason`, alongside the already-re-exported `SteeringMessage`), and update `runLoop` to handle `null` budgets and interactive checkpoint pauses for both step limits and stuckness. *(Note: `src/lib/agent/runTurn.ts` defines `TurnLoopOptions = Omit<AgentLoopOptions, 'onStreamChunk' | 'onComplete' | 'onError'>` and spreads `...loop` directly into `runAgentLoop`, so `runTurnCore` automatically inherits `maxIterations: number | null`, `onCheckpoint`, and `onSteering` with no changes needed to `runTurn.ts`.)*

## Steps

1. **Create `src/lib/agent/loop/checkpoint.ts`**:
   - Define and export:
     ```ts
     import type { StuckReason } from '#lib/agent/loop/stuckness.ts';
     import type { SteeringMessage } from '#lib/agent/loop/steeringQueue.ts';

     export type CheckpointEvent =
     	| { kind: 'step_limit'; stepsTaken: number; stepBudget: number; stepIncrement: number }
     	| { kind: 'stuck'; reason: StuckReason; detail: string; stepsTaken: number };

     export type CheckpointDecision =
     	| { action: 'continue'; extraSteps?: number; steering?: SteeringMessage }
     	| { action: 'unlimited'; steering?: SteeringMessage }
     	| { action: 'wrap_up' };

     /** Cap free retries for externally blocked web reads when maxIterations is null. */
     export const UNLIMITED_MAX_FREE_RETRIES = 20;
     ```
     (`stepIncrement` carries the initial chunk size `initialBudget` so UI buttons like `Continue (+N)` always display the exact increment `N` added on every pause, not the cumulative `stepBudget`.)
   - Export `STUCK_CONTINUE_NUDGE`:
     `'The user chose to continue after repeated tool calls or errors. Do not repeat the same failing call — try a meaningfully different approach, or explain clearly what is blocking you.'`
   - Implement `awaitLoopCheckpoint(ctx: LoopContext, event: CheckpointEvent): Promise<CheckpointDecision>`:
     1. Guard first: `if (ctx.signal?.aborted) throw new DOMException('Aborted', 'AbortError');` so an already-aborted turn never releases the slot or invokes `onCheckpoint`.
     2. Call `ctx.slot?.release()` immediately so other tabs and background jobs can use the inference lane while waiting for the user.
     3. Await `raceWithAbort(ctx.options.onCheckpoint!(event), ctx.signal)` (so cancelling the turn while paused throws `AbortError` cleanly without hanging).
     4. Call `await ctx.slot?.reacquire()` before returning the decision (if cancelled while waiting in the queue to reacquire, `reacquire()` throws `AbortError`).
     5. Return the `CheckpointDecision`.
   - Export small helper functions `handleStepLimitCheckpoint(...)` and `handleStuckCheckpoint(...)` to keep `runLoop` in `loop.ts` well under ESLint's 80-line-per-function and complexity limits.
2. **Export `deliverExplicitSteering` from `src/lib/agent/loop/steeringQueue.ts`**:
   - Export `deliverExplicitSteering(ctx: LoopContext, steering: SteeringMessage, iteration: number): boolean` which filters `steering` using the same non-empty rule as `queuedSteering` (`text.trim() !== '' || (images?.length ?? 0) > 0`). If empty, return `false`; otherwise call `appendSteering(ctx, [steering], iteration)` and return `true`.
3. **Update `src/lib/agent/loop/context.ts`**:
   - Change `LoopContext.maxIterations` type to `number | null`.
   - In `buildLoopContext`, set `maxIterations: options.maxIterations === undefined ? 8 : options.maxIterations` (preserving default `8` for callers/tests that omit `maxIterations`, while preserving `null` for unlimited turns).
4. **Update `src/lib/agent/loop/forcedFinal.ts`**:
   - Widen the `stopReason` parameter of `runMaxIterationsFinalSynthesis` from `'max_iterations' | 'forced_stop'` to `'max_iterations' | 'forced_stop' | 'complete'`.
5. **Update `src/lib/agent/loop.ts`**:
   - Re-export `type CheckpointEvent`, `type CheckpointDecision` from `#lib/agent/loop/checkpoint.ts` and `type StuckReason` from `#lib/agent/loop/stuckness.ts` (`type SteeringMessage` is already re-exported on line 42 of `loop.ts`).
   - Update `AgentLoopOptions`:
     - `maxIterations?: number | null;`
     - `onCheckpoint?: (event: CheckpointEvent) => Promise<CheckpointDecision>;`
   - Update `runLoop` to track `let budget: number | null = ctx.maxIterations;`, `const initialBudget = ctx.maxIterations;`, and `let stopReason: 'max_iterations' | 'forced_stop' | 'complete' = 'max_iterations';`:
     - Replace `while (consumed < ctx.maxIterations)` with `for (;;)`:
       1. **First**, check `if (ctx.signal?.aborted) throw new DOMException('Aborted', 'AbortError');` and `if (iteration > 0 && options.stopBeforeRound?.()) { logDebug('agent', 'branch=capped stop', { iteration }); options.onComplete({ stopReason: 'capped' }); return; }` — always checked *before* any checkpoint so an already-aborted or externally capped turn never releases the slot or pops a checkpoint prompt.
       2. **Second**, check `if (budget !== null && consumed >= budget)`:
          - If `!options.onCheckpoint`: set `stopReason = 'max_iterations'` and `break`.
          - Else call `handleStepLimitCheckpoint`: await `awaitLoopCheckpoint(ctx, { kind: 'step_limit', stepsTaken: consumed, stepBudget: budget, stepIncrement: initialBudget ?? budget })`:
            - If `decision.action === 'wrap_up'`: set `stopReason = 'complete'` and `break`.
            - If `decision.action === 'unlimited'`: set `budget = null`.
            - If `decision.action === 'continue'`: set `budget += decision.extraSteps ?? initialBudget ?? 10`.
            - If `decision.steering`: call `deliverExplicitSteering(ctx, decision.steering, iteration)`.
       3. Increment `iteration` and run `const outcome = await runIteration(ctx, state, nudges, iteration)`.
       4. If `outcome === 'complete'`, return.
       5. If `outcome === 'break'`:
          - If `state.stuckEvent && options.onCheckpoint`:
            - Consume `const stuck = state.stuckEvent; state.stuckEvent = null;`
            - Account for this iteration cleanly: if `!state.allWebReadsBlocked` then `consumed++` (since `iteration.ts` already ran the tool batch and populated `state.allWebReadsBlocked` before returning `'break'`).
            - Call `handleStuckCheckpoint`: await `awaitLoopCheckpoint(ctx, { kind: 'stuck', reason: stuck.reason, detail: stuck.detail, stepsTaken: consumed })`:
              - If `decision.action === 'wrap_up'`: set `stopReason = 'complete'` and `break`.
              - Otherwise (`'continue'` or `'unlimited'`):
                - Call `state.stuckness.resetAfterContinue()`.
                - If `decision.action === 'unlimited'`, set `budget = null`.
                - Else if `budget !== null && (decision.extraSteps !== undefined || consumed >= budget)`: extend `budget += decision.extraSteps ?? initialBudget ?? 10` so resuming from stuckness on the final step of a budget never triggers an immediate back-to-back `step_limit` pause before the model acts.
                - Call `const delivered = decision.steering ? deliverExplicitSteering(ctx, decision.steering, iteration) : false;`.
                - If `!delivered`: `appendMessage(ctx, { role: 'user', content: automaticCheck(STUCK_CONTINUE_NUDGE) })`.
                - `continue` the loop.
          - Else (degraded/malformed break, or no `onCheckpoint` handler): set `stopReason = 'forced_stop'` and `break`.
       6. For `outcome === 'continue'`, preserve the exact existing `allWebReadsBlocked` / `steeringContinue` / `consumed++` accounting, using `budget ?? UNLIMITED_MAX_FREE_RETRIES` as the free-retry cap.
     - After the loop breaks, call `await runMaxIterationsFinalSynthesis(ctx, state, nudges, stopReason)`.
6. **Write `src/lib/agent/loop/checkpoint.test.ts`**:
   - Test `maxIterations: null` running >15 tool iterations without pausing and finishing naturally with `stopReason: 'complete'`.
   - Test `maxIterations: null` capping `allWebReadsBlocked` free retries at `UNLIMITED_MAX_FREE_RETRIES` (20).
   - Test step-limit checkpoint across multiple pauses:
     - Pause #1 (budget 3) reports `{ stepsTaken: 3, stepBudget: 3, stepIncrement: 3 }`; `continue` extends budget to 6 without injecting wrap-up text.
     - Pause #2 reports `{ stepsTaken: 6, stepBudget: 6, stepIncrement: 3 }` (confirming `stepIncrement` stays `3`).
     - `continue` with custom `extraSteps` and with `steering` (fires `onSteering`, delivers steering message + `steeringNote`).
     - `unlimited` lifts budget for remainder of turn; never prompts on step limit again.
     - `wrap_up` runs final synthesis and calls `onComplete({ stopReason: 'complete' })`, NOT `'max_iterations'`.
     - Abort before or during `onCheckpoint` throws `AbortError` without calling `onCheckpoint` (when pre-aborted) and without running final synthesis.
   - Test stuckness checkpoint (`repeated_tool`, `ping_pong`, `error_streak`):
     - `continue` without steering resets stuckness counters and appends `STUCK_CONTINUE_NUDGE`.
     - `continue` with empty steering `{ text: '   ', images: [] }` still appends `STUCK_CONTINUE_NUDGE`.
     - `continue` with non-empty steering resets stuckness counters, delivers steering, and does NOT append `STUCK_CONTINUE_NUDGE`.
     - Stuckness triggered on the final step of a finite budget (`stepsTaken === budget`) extends budget on `continue` so no back-to-back `step_limit` pause occurs.
     - `wrap_up` runs final synthesis with `stopReason: 'complete'`.
   - Test inference slot release before `onCheckpoint` resolves and `reacquire()` immediately after.
   - Test omitting `onCheckpoint` preserves exact legacy `max_iterations` and `forced_stop` behavior.

## Build gate

Run `make check` (`npm run lint`, `npm run format:check`, `npm run check`, `npm run test`, `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`). All checks must pass with zero warnings.

## Test plan

- `npx vitest run src/lib/agent/loop/checkpoint.test.ts src/lib/agent/loop.test.ts src/lib/agent/loop/context.test.ts src/lib/agent/loop/forcedFinal.test.ts`
- Confirm all existing `loop.test.ts` cases pass unmodified (confirming full backward compatibility for non-interactive callers).

## Commit

```
feat(agent): add unlimited iterations and mid-turn checkpoint protocol
```

## Rollback

Revert this phase's commit cleanly with `git revert`. No settings schema, store, or UI files depend on it yet, so rollback has zero side effects on callers.
