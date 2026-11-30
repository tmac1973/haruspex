# Phase 03 — Toggleable Step-Limit Settings, Legacy Migration & Settings UI

**Depends on:** Phase 01, Phase 02 · **Enables:** Phase 04, Phase 05, Phase 06

## Goal

Make step limits toggleable (Unlimited vs. numeric cap in range `5–500`) across all four interactive tabs in `AppSettings`, migrate untouched legacy defaults cleanly while preserving user overrides, update all four tab turn-runners to pass `number | null` (keeping remote guest paths bounded), and update all four Settings UI sections so users can turn step limits off or back on while keeping their remembered step count.

## Files touched

- `src/lib/stores/settings.ts` — Add companion boolean flags (`codeMaxIterationsEnabled`, `shellMaxIterationsEnabled`, `chatMaxIterationsEnabled`, `notebooks.chatMaxIterationsEnabled`) and `stepLimitsMigrated`, raise max clamp to `500`, change `chatMaxIterations` default to `15`, implement one-time legacy-default migration in `load()`, and export `number | null` step-limit resolvers for all four tabs.
- `src/lib/stores/settings.test.ts` — Update legacy default/clamp assertions and add comprehensive tests for new defaults, `5–500` bounds, Deep Research behavior when Chat limit is off vs. on, and all upgrade migration paths.
- `src/lib/code/runCodeTurn.ts` — Resolve `maxIterations` via `codeTurnMaxIterations(settings)` for local Code turns, keeping remote Code turns (`o.remote === true`) bounded by `codeTurnMaxIterations(settings) ?? clampStepLimit(settings.codeMaxIterations, 40)`.
- `src/lib/shell/runShellTurn.ts` — Widen `ShellTurnOptions.maxIterations` to `number | null`, defaulting only `undefined` to `40` (passing through explicit `null` into `runTurnCore`, which inherits `AgentLoopOptions` directly).
- `src/lib/shell/runShellTurn.test.ts` — Add test verifying explicit `maxIterations: null` passes through as `null` while omitted still defaults to `40`.
- `src/lib/stores/shell.svelte.ts` — Pass `shellTurnMaxIterations(getSettings())` into `runShellTurn`.
- `src/lib/stores/shell.test.ts` — Update mock settings to include `shellMaxIterationsEnabled` and verify unlimited (`null`) vs. capped pass-through.
- `src/lib/stores/chat.svelte.ts` — Pass `chatTurnMaxIterations(s.chatMaxIterations, exhaustive, s.chatMaxIterationsEnabled)` into `runAgentLoop` (local Chat turns only; remote web chat guests route through `src/lib/remote/driver.ts` → `runEphemeralTurn` with `maxIterations: undefined` and stay bounded at 10/25).
- `src/lib/agent/runEphemeralTurn.ts` — Widen `EphemeralTurnOptions.maxIterations` to `number | null` (`undefined` still falls back to `deepResearch ? 25 : 10`; explicit `null` passes through into `runTurnCore`).
- `src/lib/agent/runEphemeralTurn.test.ts` — Add test verifying explicit `maxIterations: null` passes through as `null`.
- `src/lib/notebooks/notebookChat.svelte.ts` — Add optional `opts?: { remote?: boolean }` to `sendNotebookChat`, passing `notebookChatMaxIterations(s.notebooks?.chatMaxIterations, s.notebooks?.chatMaxIterationsEnabled)` for local turns and keeping remote peer turns (`opts?.remote`) bounded via `?? clampStepLimit(s.notebooks?.chatMaxIterations, 25)`.
- `src/lib/engine/notebooks.ts` — Pass `{ remote: true }` to `sendNotebookChat(op.notebookId, op.text, { remote: true })` for `notebooks.chat.send`.
- `src/lib/components/settings/CodeSection.svelte` — Add "Limit steps per task" toggle above the `5–500` numeric input (`step="1"`, disabled when off while preserving the remembered value).
- `src/lib/components/settings/ShellSection.svelte` — Add "Limit steps per turn" toggle above the `5–500` numeric input (`step="1"`).
- `src/lib/components/settings/ChatSection.svelte` — Add "Limit steps per turn" toggle above the `5–500` numeric input (`step="1"`).
- `src/lib/components/settings/NotebooksSection.svelte` — Add "Limit steps per turn" toggle above the `5–500` numeric input (`step="1"`).

## Steps

1. **Update `src/lib/stores/settings.ts`**:
   - Define shared constants:
     - `export const MIN_MAX_ITERATIONS = 5;`
     - `export const MAX_MAX_ITERATIONS = 500;`
     - Keep `export const MIN_CHAT_MAX_ITERATIONS = MIN_MAX_ITERATIONS;` and `export const MAX_CHAT_MAX_ITERATIONS = MAX_MAX_ITERATIONS;` as aliases.
     - Private migration constants: `LEGACY_CODE_MAX_ITERATIONS = 40`, `LEGACY_SHELL_MAX_ITERATIONS = 40`, `LEGACY_CHAT_MAX_ITERATIONS = 10`.
   - Export `clampStepLimit(setting: number | undefined, fallback: number): number` — if `typeof setting === 'number' && Number.isFinite(setting)`, return `clampInt(setting, MIN_MAX_ITERATIONS, MAX_MAX_ITERATIONS)`, else `fallback`.
   - Extend `AppSettings` (and `NotebooksSettings`):
     - `codeMaxIterationsEnabled: boolean;` (default `false`)
     - `shellMaxIterationsEnabled: boolean;` (default `false`)
     - `chatMaxIterationsEnabled: boolean;` (default `true`)
     - `notebooks.chatMaxIterationsEnabled: boolean;` (default `true`)
     - `stepLimitsMigrated?: boolean;`
   - Update `defaults`:
     - `codeMaxIterations: 40`, `codeMaxIterationsEnabled: false`
     - `shellMaxIterations: 40`, `shellMaxIterationsEnabled: false`
     - `chatMaxIterations: 15`, `chatMaxIterationsEnabled: true`
     - `notebooks: { semanticSearch: false, chatMaxIterations: 25, chatMaxIterationsEnabled: true }`
     - `stepLimitsMigrated: true` (so fresh installs immediately persist `stepLimitsMigrated: true` on their first save and never trigger legacy migration on a later restart if the user intentionally enables Code at `40` or sets Chat to `10`).
   - Implement one-time migration in `load()` following the existing `reasoningEffortDefaulted` / `maxResponseTokensFileWriteDefaulted` pattern (setting `stepLimitsMigrated: true` on the returned in-memory settings object so it persists on the next settings save without doing an extra write inside `load()`):
     - Check `const stepLimitsMigrated = parsed.stepLimitsMigrated === true;`.
     - Compute `rawShellMax = rest.shellMaxIterations ?? rest.codeMaxIterations`.
     - If `!stepLimitsMigrated`:
       - **Code:** If `rest.codeMaxIterations === undefined || rest.codeMaxIterations === LEGACY_CODE_MAX_ITERATIONS`, set `codeMaxIterationsEnabled = false` and `codeMaxIterations = defaults.codeMaxIterations` (`40`). Otherwise, set `codeMaxIterationsEnabled = true` and `codeMaxIterations = clampStepLimit(rest.codeMaxIterations, defaults.codeMaxIterations)`.
       - **Shell:** If `rawShellMax === undefined || rawShellMax === LEGACY_SHELL_MAX_ITERATIONS`, set `shellMaxIterationsEnabled = false` and `shellMaxIterations = defaults.shellMaxIterations` (`40`). Otherwise, set `shellMaxIterationsEnabled = true` and `shellMaxIterations = clampStepLimit(rawShellMax, defaults.shellMaxIterations)`.
       - **Chat:** If `rest.chatMaxIterations === undefined || rest.chatMaxIterations === LEGACY_CHAT_MAX_ITERATIONS`, set `chatMaxIterationsEnabled = true` and `chatMaxIterations = defaults.chatMaxIterations` (`15`). Otherwise, set `chatMaxIterationsEnabled = true` and `chatMaxIterations = clampStepLimit(rest.chatMaxIterations, defaults.chatMaxIterations)`.
       - **Notebooks:** Set `notebooks.chatMaxIterations = clampStepLimit(rest.notebooks?.chatMaxIterations, defaults.notebooks.chatMaxIterations)` and `notebooks.chatMaxIterationsEnabled = rest.notebooks?.chatMaxIterationsEnabled ?? true`.
     - If `stepLimitsMigrated`: preserve stored booleans (`?? defaults.*Enabled`) and clamp numeric values via `clampStepLimit`.
     - Return `stepLimitsMigrated: true` on the loaded settings object so any later intentional pick of `40` or `10` is preserved.
   - Export step-limit resolver functions (all returning `number | null`):
     - `codeTurnMaxIterations(s: Pick<AppSettings, 'codeMaxIterations' | 'codeMaxIterationsEnabled'> = getSettings()): number | null` — returns `null` if `!s.codeMaxIterationsEnabled`, else `clampStepLimit(s.codeMaxIterations, defaults.codeMaxIterations)`.
     - `shellTurnMaxIterations(s: Pick<AppSettings, 'shellMaxIterations' | 'shellMaxIterationsEnabled'> = getSettings()): number | null` — returns `null` if `!s.shellMaxIterationsEnabled`, else `clampStepLimit(s.shellMaxIterations, defaults.shellMaxIterations)`.
     - `chatTurnMaxIterations(setting: number, deepResearch: boolean, enabled = true): number | null` — if `!enabled`, returns `null` (unlimited even for Deep Research); else `const steps = clampStepLimit(setting, defaults.chatMaxIterations); return deepResearch ? Math.max(DEEP_RESEARCH_MIN_ITERATIONS, steps) : steps;`.
     - `notebookChatMaxIterations(setting: number | undefined, enabled = true): number | null` — if `!enabled`, returns `null`; else `clampStepLimit(setting, defaults.notebooks.chatMaxIterations)`.
2. **Wire the four tab turn-runners and remote-guest guards**:
   - `src/lib/code/runCodeTurn.ts`: pass `maxIterations: o.remote ? (codeTurnMaxIterations(settings) ?? clampStepLimit(settings.codeMaxIterations, 40)) : codeTurnMaxIterations(settings)` so local Code turns honor the Unlimited toggle while remote Code turns always stay bounded.
   - `src/lib/shell/runShellTurn.ts`: widen `maxIterations?: number | null`, and in `drive()` change `options.maxIterations ?? 40` to `options.maxIterations === undefined ? 40 : options.maxIterations`.
   - `src/lib/stores/shell.svelte.ts`: pass `maxIterations: shellTurnMaxIterations(getSettings())`.
   - `src/lib/stores/chat.svelte.ts`: pass `maxIterations: chatTurnMaxIterations(s.chatMaxIterations, exhaustive, s.chatMaxIterationsEnabled)` (remote web chat guests run via `src/lib/remote/driver.ts` → `runEphemeralTurn` with `maxIterations: undefined` and remain bounded at 10/25).
   - `src/lib/agent/runEphemeralTurn.ts`: widen `maxIterations?: number | null`, and change `options.maxIterations ?? (options.deepResearch ? 25 : 10)` to `options.maxIterations === undefined ? (options.deepResearch ? 25 : 10) : options.maxIterations`.
   - `src/lib/notebooks/notebookChat.svelte.ts` & `src/lib/engine/notebooks.ts`: add optional `opts?: { remote?: boolean }` to `sendNotebookChat`; pass `{ remote: true }` from `src/lib/engine/notebooks.ts`; compute `const limit = notebookChatMaxIterations(s.notebooks?.chatMaxIterations, s.notebooks?.chatMaxIterationsEnabled)` and pass `maxIterations: opts?.remote ? (limit ?? clampStepLimit(s.notebooks?.chatMaxIterations, 25)) : limit`.
3. **Update all four Settings UI sections** (`CodeSection.svelte`, `ShellSection.svelte`, `ChatSection.svelte`, `NotebooksSection.svelte`):
   - In every section, use the exact same layout: a checkbox `<label class="toggle-row">` directly above the existing `<label class="row">` numeric input:
     - Code: checkbox `"Limit steps per task"` + `<input type="number" min={MIN_MAX_ITERATIONS} max={MAX_MAX_ITERATIONS} step="1" disabled={!codeMaxIterationsEnabled}>`.
     - Shell / Chat / Notebooks: checkbox `"Limit steps per turn"` + `<input type="number" min={MIN_MAX_ITERATIONS} max={MAX_MAX_ITERATIONS} step="1" disabled={!enabled}>`.
   - Using `step="1"` avoids HTML5 `stepMismatch` validation failures for valid custom integers like `12` or `17`.
   - Toggling the checkbox persists `{ ...Enabled }` immediately without clearing the numeric value; blurring/Enter on the number input clamps via `clampStepLimit` (`5–500`) and persists it.
   - Set Phase-03-accurate `<p class="help">` copy (upgraded to mention pausing at checkpoints in Phases 04–06 as each tab wires `CheckpointBar`):
     - Code / Shell / Notebooks: `'When off, the agent runs until finished (stopping early only if stuck). When on, the turn wraps up after this many steps.'`
     - Chat: `'When off, the agent runs until finished (stopping early only if stuck). When on, the turn wraps up after this many steps (Deep Research uses at least 25).'`
4. **Update and expand tests**:
   - Update `src/lib/stores/settings.test.ts` to test:
     - Fresh install defaults: Code off (40), Shell off (40), Chat on (15), Notebooks on (25).
     - `5–500` clamping on all four resolvers (including arbitrary integers like `12` and `350`).
     - `chatTurnMaxIterations(15, true, false)` returns `null` (Deep Research respects the off toggle); `chatTurnMaxIterations(15, true, true)` returns `25`.
     - Legacy upgrade with untouched `{ codeMaxIterations: 40, shellMaxIterations: 40, chatMaxIterations: 10 }` migrates Code & Shell to disabled, Chat to enabled at `15`, and sets `stepLimitsMigrated: true`.
     - Legacy upgrade with customized `{ codeMaxIterations: 80, shellMaxIterations: 60, chatMaxIterations: 20 }` keeps all three enabled at `80`, `60`, `20`.
     - Legacy upgrade with corrupted/out-of-range values (e.g., `NaN`, `9999`) clamps via `clampStepLimit`.
     - Post-migration load (`stepLimitsMigrated: true`) with `{ codeMaxIterations: 40, codeMaxIterationsEnabled: true, chatMaxIterations: 10, chatMaxIterationsEnabled: true }` keeps both untouched.
   - Update `src/lib/stores/shell.test.ts`, `src/lib/shell/runShellTurn.test.ts`, and `src/lib/agent/runEphemeralTurn.test.ts`.

## Build gate

Run `make check` (`npm run lint`, `npm run format:check`, `npm run check`, `npm run test`, `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`). All checks must pass with zero warnings.

## Test plan

- `npx vitest run src/lib/stores/settings.test.ts src/lib/stores/shell.test.ts src/lib/shell/runShellTurn.test.ts src/lib/agent/runEphemeralTurn.test.ts`
- Manual check in dev UI (`make dev`): verify Settings → Code, Shell, Chat, and Notebooks each show the checkbox toggle above the `5–500` numeric input, toggling off remembers the previous number when toggled back on, arbitrary integers like `12` save cleanly, and Code/Shell default to off while Chat (15) and Notebooks (25) default to on.

## Commit

```
feat(settings): make interactive step limits toggleable with legacy migration
```

## Rollback

Revert this phase's commit with `git revert`. Existing numeric fields (`codeMaxIterations`, `shellMaxIterations`, `chatMaxIterations`, `notebooks.chatMaxIterations`) remain intact in saved settings JSON; unknown companion boolean keys are harmlessly ignored by older builds.
