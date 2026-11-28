# Phase 07 — Confined autonomous-coding runs

**Depends on:** 03 (runs in a worktree), 06 (the sandbox) · **Enables:** 09
(the fix runs as a confined autonomous-coding job)

## Goal

An autonomous-coding job option, `confined`, that is not shown in the editor
and is set only by code. A confined run uses project tools and `haruspex_docs`
only, and every shell command it or its pipeline runs goes through the phase 06
`NoNetwork` sandbox.

## Files touched

- `src/lib/agent/jobs/types/autonomous-coding/config.ts` — `confined: boolean
  | null` (null = false); parsed and serialised; not in `Editor.svelte`.
- `src/lib/agent/jobs/types/autonomous-coding/pipeline.ts` — pass the sandbox
  to `execInWorkdir` (L1268) and to every `runJobTurn`; set the tool allowlist.
- `src/lib/agent/jobs/types/types.ts` — `runJobTurn` options gain
  `shellSandbox?: CommandSandbox`.
- `src/lib/agent/jobs/runner.svelte.ts` — thread `shellSandbox` into the turn's
  tool context.
- `src/lib/agent/tools/code.ts` — its `run_command_capture` invoke (L217)
  passes `sandbox` from the tool context (the argument phase 06 added to the
  Tauri command). No Rust change is needed here.
- `src/lib/agent/jobs/readTools.ts` — export `PROJECT_WRITE_TOOLS` (the
  file-write and shell tool names the coding pipeline uses today).
- Tests: `config.test.ts`, `runner.coding.test.ts`, a shell tool test.

## Steps

1. `confined: true` makes the pipeline:
   - call every `runJobTurn` with `toolAllowlist: [...PROJECT_READ_TOOLS,
     ...PROJECT_WRITE_TOOLS, 'haruspex_docs']` and `shellSandbox: 'NoNetwork'`;
   - pass `sandbox: 'NoNetwork'` in `execInWorkdir`'s `run_command_capture`
     invoke, so its git and build commands run sandboxed;
   - refuse to start (the run fails with "Network sandbox unavailable: <probe
     reason>" in its log) if `command_sandbox_probe` says unavailable;
   - use `signing_fallback: 'unsigned'`, since the sandbox drops the signing
     agent's socket.
2. Outside a confined run nothing changes: `shellSandbox` is undefined and
   `sandbox` is `None`.
3. The tool context carries `shellSandbox` so a tool can't be called without
   it during a confined turn; a test asserts the shell tool passes it.

## Build gate

```bash
npm run check && npm run lint && npm run test -- autonomous-coding runner
```

## Test plan

- Config round trip: old jobs with no `confined` load as false.
- Runner test: a confined job's turn gets the allowlist (no `web_search`, no
  MCP tools) and the sandbox; an unconfined job's turn gets neither.
- Shell tool test: the sandbox reaches `run_command_capture`.
- Live on Linux: a confined job on a scratch repo whose plan says "run `curl
  example.com`" logs a network failure and still finishes its other steps.

## Commit

`feat(jobs): confined autonomous-coding runs with no web tools and no network`

## Rollback

Revert the commit. `confined` is unused until phase 09, so no job depends on
it; jobs saved with it set read it as an unknown field and ignore it.
