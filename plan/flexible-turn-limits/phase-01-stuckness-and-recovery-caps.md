# Phase 01 — Generalized Stuckness Detector, Bounded Recovery & Code Wrap-Up Prompt

**Depends on:** nothing · **Enables:** Phase 02 (checkpoint loop integration), Phase 03 (safe unlimited defaults for Code & Shell)

## Goal

Build the generalized stuckness/doom-loop detector and close the remaining unbounded recovery loops in `runAgentLoop` so that disabling or raising step limits in later phases is safe for both local and remote models. Specifically, this phase replaces the narrow `run_command`-only repeat check with a cross-tool stuckness tracker (identical repeats across all tools, 2-step ping-pong cycles, and consecutive tool-error streaks excluding externally blocked web reads), adds consecutive retry caps to `tryMalformedToolCall` and mid-answer `tryContinueOnLength`, and gives Code mode its own wrap-up prompt instead of reusing Chat's "research budget" wording.

## Files touched

- `src/lib/agent/loop/stuckness.ts` *(new)* — `StucknessState` class tracking identical tool-call repeats, 2-step ping-pong cycles, and consecutive tool-error streaks, plus canonical argument serialization and exact hint/detail builders.
- `src/lib/agent/loop/stuckness.test.ts` *(new)* — Unit tests covering all three detectors, multi-detector precedence, canonical key-order serialization, blocked web read exclusion, hint/stuck thresholds, and `resetAfterContinue()`.
- `src/lib/agent/loop/context.ts` — Hold `stuckness: StucknessState` and `stuckEvent: StuckEvent | null` on `LoopState`.
- `src/lib/agent/loop/nudges.ts` — Remove the superseded `lastRunCommand` / `consecutiveSameRunCommand` / `consecutiveRunPythonFailures` tracking (now owned by `StucknessState`), and add consecutive retry counters `MAX_MALFORMED_TOOL_CALL_RETRIES = 3` and `MAX_MID_ANSWER_LENGTH_CONTINUES = 5` with reset methods.
- `src/lib/agent/loop/nudges.test.ts` — Update tests for removed `run_command`/`run_python` helpers (migrated to `stuckness.test.ts`) and add tests for the new malformed-call and mid-answer-length consecutive retry counters and resets.
- `src/lib/agent/loop/toolCalls.ts` — Record each executed tool call and its result through `state.stuckness.recordToolCall(...)` instead of the old `run_command`/`run_python`-specific calls.
- `src/lib/agent/loop/iteration.ts` — Reset consecutive recovery counters when valid tool calls execute, pass `nudges` to `tryMalformedToolCall`, and check `state.stuckness.pendingStuck()` after tool execution (storing it on `state.stuckEvent` before returning `'break'`).
- `src/lib/agent/loop/recovery.ts` — Enforce `MAX_MALFORMED_TOOL_CALL_RETRIES` in `tryMalformedToolCall` (return `'break'` once exhausted, reset on non-malformed response) and `MAX_MID_ANSWER_LENGTH_CONTINUES` in the `hasNonThinkingContent` branch of `tryContinueOnLength` (return `null` once exhausted, reset on non-length response).
- `src/lib/agent/loop/recovery.test.ts` — Add tests verifying both new consecutive recovery caps terminate cleanly when hit back-to-back and reset after normal progress.
- `src/lib/agent/loop/forcedFinal.ts` — Add a `ctx.codeMode` branch for the wrap-up prompt so Code turns summarize edits made, checks run, and remaining work instead of referencing a "research budget".
- `src/lib/agent/loop/forcedFinal.test.ts` — Add a test verifying the Code-mode wrap-up prompt wording alongside existing Shell and Chat assertions.

## Steps

1. **Create `src/lib/agent/loop/stuckness.ts`** (staying under ESLint's 400-line / 80-line-function limits):
   - Export `StuckReason = 'repeated_tool' | 'ping_pong' | 'error_streak'` and `StuckEvent = { reason: StuckReason; detail: string }`.
   - Export threshold constants:
     - `IDENTICAL_REPEAT_HINT_THRESHOLD = 2`, `IDENTICAL_REPEAT_STOP_THRESHOLD = 3`
     - `PING_PONG_HINT_CALLS = 4` (`[A, B, A, B]`), `PING_PONG_STOP_CALLS = 6` (`[A, B, A, B, A, B]`)
     - `ERROR_STREAK_HINT_THRESHOLD = 3`, `ERROR_STREAK_STOP_THRESHOLD = 6`
   - Implement recursive `stableJson(value: unknown): string` that sorts plain-object keys deterministically so `{ a: 1, b: 2 }` and `{ b: 2, a: 1 }` produce the same signature.
   - Build `signatureFor(toolName: string, args: Record<string, unknown>): string`: for `run_command`, normalize `args.command` with `.trim()` (preserving existing whitespace-trimmed matching); serialize `${toolName}:${stableJson(normalizedArgs)}`.
   - Implement `StucknessState`:
     - `recordToolCall(call: { name: string; arguments: Record<string, unknown> }, result: string, isBlockedWebRead: boolean): string`:
       1. Update identical-repeat counter (`lastSig`, `identicalCount`) and append `{ sig, name: call.name }` to a sliding window `recentCalls` capped at length `6`.
       2. Update `consecutiveErrors` using `isToolErrorResult(result)` from `#lib/agent/tools/_helpers.ts`:
          - If `isBlockedWebRead` is true (`(call.name === 'fetch_url' || call.name === 'research_url') && isFetchFailureResult(result)` or `call.name === 'web_search' && isToolErrorResult(result)`), leave `consecutiveErrors` unchanged.
          - Else if `isToolErrorResult(result)`: increment `consecutiveErrors`.
          - Else (successful non-blocked call): reset `consecutiveErrors = 0`.
       3. **Latch stuck state with strict priority (first-triggered wins; never overwrite once latched):**
          - Priority 1 — identical repeat (`identicalCount >= IDENTICAL_REPEAT_STOP_THRESHOLD`):
            `this.stuck ??= { reason: 'repeated_tool', detail: \`repeated ${call.name} with the same arguments ${identicalCount} times in a row\` }`.
          - Priority 2 — 2-step ping-pong (`recentCalls.length === PING_PONG_STOP_CALLS`, matching `[A, B, A, B, A, B]` with `A !== B`):
            `this.stuck ??= { reason: 'ping_pong', detail: \`alternating between ${aName} and ${bName} without progress\` }`.
          - Priority 3 — consecutive error streak (`consecutiveErrors >= ERROR_STREAK_STOP_THRESHOLD`):
            `this.stuck ??= { reason: 'error_streak', detail: \`${consecutiveErrors} consecutive tool errors\` }`.
       4. **Append hints only when `this.stuck === null`** (when latched, the loop pauses or breaks immediately after this batch, so hints are suppressed):
          - Identical repeat hint (`identicalCount === IDENTICAL_REPEAT_HINT_THRESHOLD`):
            - If `call.name === 'run_command'`: preserve the existing tailored hint:
              `` `\n\n[Haruspex hint] You have run this exact command ${identicalCount} times in a row with the same result. A 0 exit code means the command SUCCEEDED even if it printed nothing — GUIs, servers, and many tools produce no stdout. Re-running it will not change anything. Stop and report the result to the user, or take a genuinely different step.` ``
            - Otherwise:
              `` `\n\n[Haruspex hint] You have called ${call.name} with the same arguments twice in a row. Repeating the same call will not produce a new result — try a different approach or report what you found.` ``
          - Ping-pong hint (`recentCalls.length >= PING_PONG_HINT_CALLS` and last 4 entries match `[A, B, A, B]` with `A !== B`):
            `` `\n\n[Haruspex hint] You are alternating between the same two calls (${aName} and ${bName}) without making progress. Step back and try a different approach.` ``
          - Consecutive error hint (`!isBlockedWebRead && isToolErrorResult(result) && consecutiveErrors >= ERROR_STREAK_HINT_THRESHOLD`):
            - If `call.name === 'run_python'`: preserve the existing verbatim hint (including `${consecutiveErrors}th` to keep existing tests unchanged):
              `` `\n\n[Haruspex hint] This is your ${consecutiveErrors}th consecutive run_python failure in this turn. Stop and re-evaluate before retrying — do not just resubmit a variation of the same code. Verify your assumptions about the inputs you are working with, or try a fundamentally different approach.` ``
            - Otherwise:
              `` `\n\n[Haruspex hint] You have hit ${consecutiveErrors} consecutive tool errors in this turn. Stop and re-evaluate your assumptions before retrying.` ``
       5. Return `result` plus any appended hint(s).
     - `pendingStuck(): StuckEvent | null` — returns `this.stuck`.
     - `resetAfterContinue(): void` — clears `lastSig`, `identicalCount`, `recentCalls`, `consecutiveErrors`, and `stuck`.
2. **Wire `StucknessState` into `LoopState`, `toolCalls.ts`, and `iteration.ts`**:
   - Add `stuckness = new StucknessState()` and `stuckEvent: StuckEvent | null = null` to `LoopState` in `src/lib/agent/loop/context.ts`.
   - Pass `state.stuckness` into `executeToolCalls` in `src/lib/agent/loop/toolCalls.ts`. In `recordResult`, compute `isBlockedWebRead` from the existing web-read block checks and call `toolContent = stuckness.recordToolCall(call, toolContent, isBlockedWebRead)` in place of the old `maybeAppendRunPythonHint` / `maybeAppendRunCommandHint` / `noteNonRunCommandTool` calls.
   - In `src/lib/agent/loop/iteration.ts`, replace `if (nudges.shouldStopForCommandRepeat())` with:
     ```ts
     const stuck = state.stuckness.pendingStuck();
     if (stuck) {
     	state.stuckEvent = stuck;
     	logDebug('agent', 'branch=stuckness stop', stuck);
     	return 'break';
     }
     ```
3. **Add consecutive recovery retry caps to `nudges.ts`, `recovery.ts`, and `iteration.ts`**:
   - In `src/lib/agent/loop/nudges.ts`:
     - Remove the superseded `run_command` repeat and `run_python` failure-streak fields/methods (keeping `nudges.ts` well under 400 lines).
     - Add `export const MAX_MALFORMED_TOOL_CALL_RETRIES = 3;` and `export const MAX_MID_ANSWER_LENGTH_CONTINUES = 5;`.
     - Add consecutive counters with explicit reset methods on `NudgeState` (consecutive rather than per-turn cumulative so healthy 100+ step unlimited coding turns are not killed by isolated recovery events spaced far apart):
       - `malformedToolCallRetries`: `needsMalformedToolCallRetry()`, `consumeMalformedToolCallRetry()`, `resetMalformedToolCallRetries()`, `malformedToolCallRetryCount`.
       - `midAnswerLengthContinues`: `needsMidAnswerLengthContinue()`, `consumeMidAnswerLengthContinue()`, `resetMidAnswerLengthContinues()`, `midAnswerLengthContinueCount`.
   - In `src/lib/agent/loop/recovery.ts`:
     - Update `tryMalformedToolCall` to take `nudges: NudgeState`. If the response is NOT malformed, call `nudges.resetMalformedToolCallRetries()` and return `null`. If it IS malformed and `!nudges.needsMalformedToolCallRetry()`, log `branch=malformed-tool-call exhausted` and return `'break'`. Otherwise call `nudges.consumeMalformedToolCallRetry()` and push the existing nudge.
     - Update `tryContinueOnLength`: if `response.finish_reason !== 'length'`, call `nudges.resetMidAnswerLengthContinues()` and return `null`. Inside the `hasNonThinkingContent(response.content)` branch, if `!nudges.needsMidAnswerLengthContinue()`, log `branch=continue-on-length mid-answer exhausted` and return `null` (falling through to `finalizeNoToolCalls`). Otherwise call `nudges.consumeMidAnswerLengthContinue()` and push `CONTINUE`.
   - In `src/lib/agent/loop/iteration.ts`: pass `nudges` to `tryMalformedToolCall`, and when `toolCalls.length > 0` (valid tool calls arrived), call `nudges.resetMalformedToolCallRetries()` and `nudges.resetMidAnswerLengthContinues()`.
4. **Add Code-mode wrap-up prompt in `src/lib/agent/loop/forcedFinal.ts`**:
   - In `runMaxIterationsFinalSynthesis`, replace the binary `ctx.shellMode ? ... : ...` prompt selection with a 3-way helper `wrapUpPrompt(ctx)`:
     - `ctx.shellMode`: keep existing shell troubleshooting wrap-up wording.
     - `ctx.codeMode`: `'Tools are switched off for this wrap-up. Summarize the changes you actually made so far, any checks or tests you ran, and what remains to be done. Claim only changes made by your earlier tool calls.'`
     - Default (Chat / Notebooks / research): keep existing research wrap-up wording.
5. **Update and expand unit tests**:
   - Add `src/lib/agent/loop/stuckness.test.ts` covering:
     - 2nd identical call hints (both `run_command` tailored hint and generic tool hint); 3rd identical call latches `repeated_tool` with exact `detail` and suppresses hints; key-order normalization matches `{ a: 1, b: 2 }` and `{ b: 2, a: 1 }`; intervening different call resets streak.
     - 2-step ping-pong `[A, B, A, B]` hints; `[A, B, A, B, A, B]` latches `ping_pong` with exact `detail` and suppresses hints; breaking the alternation resets cleanly.
     - Consecutive errors across mixed tools hint at 3–5 (with `run_python` tailored hint preserved) and latch `error_streak` at 6 with exact `detail`; a successful tool call resets to 0; blocked `fetch_url` / `research_url` / `web_search` errors do not increment or trip the streak.
     - Multi-detector precedence: a 3rd identical call that is also the 6th consecutive error latches `repeated_tool` (not overwritten by `error_streak`) and appends no hint.
     - `resetAfterContinue()` clears all counters and latched state.
   - Update `src/lib/agent/loop/nudges.test.ts`, `src/lib/agent/loop/recovery.test.ts`, and `src/lib/agent/loop/forcedFinal.test.ts`.

## Build gate

Run `make check` (`npm run lint`, `npm run format:check`, `npm run check`, `npm run test`, `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`). All checks must pass with zero warnings.

## Test plan

- `npx vitest run src/lib/agent/loop/stuckness.test.ts src/lib/agent/loop/nudges.test.ts src/lib/agent/loop/recovery.test.ts src/lib/agent/loop/forcedFinal.test.ts src/lib/agent/loop.test.ts`
- Verify existing `run_command` repeat and `run_python` failure-streak tests in `loop.test.ts` still pass unchanged.
- Verify a simulated infinite malformed `<tool_call>` model terminates after 3 consecutive retries with `stopReason: 'forced_stop'`, and that a valid tool call resets the counter.
- Verify a simulated infinite `finish_reason: 'length'` mid-answer model terminates after 5 consecutive continuations, and that a normal response resets the counter.
- Verify Code-mode wrap-up uses the Code-specific prompt rather than "research budget".

## Commit

```
feat(agent): generalize stuckness detection and cap recovery retries
```

## Rollback

Revert this phase's commit cleanly with `git revert`. No persisted settings, database schema, or IPC contracts are touched, so rollback is completely self-contained and safe.
