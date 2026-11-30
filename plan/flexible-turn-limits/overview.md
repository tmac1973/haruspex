# Flexible Turn Limits & Stuckness Checkpoints — Project Overview

## Problem

Haruspex currently enforces fixed, low iteration caps across all interactive tabs (`codeMaxIterations: 40`, `shellMaxIterations: 40`, `chatMaxIterations: 10`, `notebooks.chatMaxIterations: 25`, clamped to `5–200` with no way to disable them). On real multi-file coding and troubleshooting tasks, models routinely hit the 40-step ceiling while making steady progress. When that happens, `runAgentLoop` immediately runs `runMaxIterationsFinalSynthesis` — injecting a hard wrap-up prompt with tools disabled, forcing a premature summary into the conversation (currently using "research budget" wording even in Code mode), breaking the model's momentum, and forcing the user to click **Continue** to start a new turn.

At the same time, simply removing `maxIterations` today would be unsafe, especially for local models (llama.cpp / vLLM): Haruspex's runaway protection currently only hard-stops on 3 consecutive identical `run_command` calls, `run_python` failure streaks only append hints, and two recovery paths (`tryMalformedToolCall` and mid-answer `tryContinueOnLength`) have no retry cap other than `maxIterations`.

## Goals

- **Unify and soften interactive step limits across all four interactive tabs** (Code, Shell, Chat, and Notebooks), making each tab's step limit toggleable between **Unlimited** and a configurable numeric cap, with a remembered number when toggled off and back on.
- **Ship sensible per-tab defaults**: Code and Shell default to **Unlimited** (limit off); Chat defaults to **15 steps** (25 floor for Deep Research); Notebooks chat defaults to **25 steps**.
- **Migrate existing users cleanly**: untouched legacy defaults (`codeMaxIterations: 40`, `shellMaxIterations: 40`, `chatMaxIterations: 10`) migrate automatically to the new defaults, while any user-customized value stays enabled at its chosen number.
- **Replace forced mid-task wrap-ups with an in-turn pause-and-ask checkpoint** on all interactive tabs: hitting an enabled step limit pauses the loop in place, releases the held inference slot while waiting, and lets the user choose **Continue (+N)**, **Keep going (no limit)**, **Wrap up now**, **Cancel/Stop**, or **send a steering message** from the composer to resume immediately with guidance — without injecting any wrap-up message unless the user asks to wrap up.
- **Upgrade runaway protection to generalized stuckness detection** so unlimited/high-limit runs are safe for both frontier and local models:
  - Detect 3 consecutive identical tool calls `(toolName, normalizedArgs)` across *all* tools (nudge at 2, pause-and-ask at 3).
  - Detect 2-step ping-pong cycles repeating 3× in a row (e.g., `A → B → A → B → A → B`).
  - Detect 6 consecutive tool errors across tools (nudge earlier, pause-and-ask at 6).
  - Cap currently unbounded recovery nudges (`tryMalformedToolCall` and mid-answer `tryContinueOnLength`).
- **Keep unattended and non-interactive paths hard-capped**: background jobs, delegated subtasks, and remote-guest turns remain safely bounded and fall back to existing hard wrap-up / cap behavior without breaking their contracts.

## Non-goals

- **No per-turn cost/spend or wall-clock timeout caps** in this plan (step checkpoints and stuckness guards only).
- **No remote relay protocol changes** — remote Code/Chat guests do not get interactive checkpoint prompts; they fall back cleanly to existing hard wrap-up behavior.
- **No changes to background job or subtask turn budgets** (`autonomous-coding`, `audit`, `guided-planning`, `delegate` subtasks, etc. keep their existing hard caps and `forceFinalTool` / `stopBeforeRound` semantics).
- **No mid-loop "you have N steps left" soft warning prompts** injected into the model context (which encourage models to rush or skip verification).

## Users & primary flow

**Users:** Developers and everyday users running interactive turns in Haruspex's Code, Shell, Chat, and Notebooks tabs against either local models (llama.cpp / vLLM) or remote APIs.

**Primary flows:**

1. **Configuring limits in Settings:** In Settings → Code, Shell, Chat, and Notebooks, each tab shows a toggle to enable or disable its step limit alongside the numeric step input (remembered even when toggled off). Out of the box, Code and Shell have the limit off; Chat (15, 25 for Deep Research) and Notebooks (25) have it on.
2. **Normal unlimited coding/shell turn:** The user asks the Code or Shell agent to complete a multi-step task. The loop runs uninterrupted across 50, 80, or 150+ productive steps (with context compaction managing window size) until the model finishes naturally or the user interrupts/steers it.
3. **Hitting an enabled step-limit checkpoint:** On any interactive tab with a step limit enabled (e.g., Chat at 15, or Code after the user re-enables a cap at 40), reaching the limit pauses the loop cleanly before the next model call:
   - The held inference slot is released so other tabs or jobs aren't blocked while waiting.
   - An inline checkpoint bar appears in the active turn showing the step count and actions: **Continue (+N)**, **Keep going (no limit)**, **Wrap up now** (plus normal Stop/Cancel).
   - Choosing **Continue (+N)** extends the current turn's budget by N and resumes on the next iteration with zero wrap-up text injected.
   - Choosing **Keep going (no limit)** disables the cap for the remainder of the turn and resumes immediately.
   - Typing and sending a message in the composer while paused resumes the loop immediately, delivering that message as mid-turn steering (and extending the budget by N).
   - Choosing **Wrap up now** runs the final-synthesis wrap-up (with mode-appropriate wording for Code, Shell, and Chat/Notebooks) and ends the turn.
4. **Hitting a stuckness / doom-loop checkpoint:** Regardless of whether a step limit is enabled, if the model repeats an identical tool call 3× consecutively, cycles in a 2-step ping-pong 3×, or hits 6 consecutive tool errors:
   - Earlier in the streak (e.g., 2nd identical repeat), Haruspex appends a corrective hint to the tool result so the model can self-correct.
   - If the model still doesn't break out, the loop pauses in place using the same checkpoint UI, explaining *why* it paused (e.g., repeated tool call or consecutive errors), releasing the inference slot, and letting the user **Continue**, **Wrap up now**, **Cancel**, or **type a steering message** in the composer to unstick the model and resume immediately.
5. **Non-interactive / remote fallback:** If no interactive checkpoint handler is wired (jobs, subtasks, remote guests, headless turns), hitting a step limit or stuckness threshold falls back cleanly to the existing hard wrap-up (`max_iterations` / `forced_stop`).

## Constraints

- **Stack & framework:** Tauri 2 + SvelteKit 5 (strict runes mode: `$state`, `$derived`, `$effect`), TypeScript frontend, Vitest + `@testing-library/svelte` tests.
- **Inference slot discipline:** Pausing mid-turn must release `HeldSlot` while waiting for the user and re-acquire it on resume, matching existing approval/question wait patterns so a paused tab never starves other tabs or scheduled jobs.
- **Local & remote model compatibility:** Wrap-up and nudge prompts must remain compatible with llama.cpp, vLLM, Qwen chat templates (nudges sent as `user` messages with `automaticCheck(...)`), and OpenRouter / Anthropic / OpenAI backends.
- **Settings backward compatibility:** Persisted settings JSON must load cleanly for existing users without breaking or losing custom values; untouched legacy defaults migrate smoothly.
- **Architecture & lint guards:** `src/lib/sandbox/` and `src/lib/agent/tools/` must not import `stores/chat.svelte`; TS modules must stay within ESLint limits (`max-lines: 400`, `max-lines-per-function: 80`, `complexity: 15`, `max-depth: 4`); `make check` must pass.
- **IPC:** No Rust/IPC changes are required unless explicitly needed; if any Rust command or `#[ts(export)]` type changes, `scripts/export-ipc-types.sh` must be run.

## Success criteria

- A user in the Code or Shell tab can complete a 60+ step task without being interrupted by a step cap, and can re-enable a step limit anytime in Settings (with their previous number preserved).
- Existing users who never changed `codeMaxIterations` (40), `shellMaxIterations` (40), or `chatMaxIterations` (10) automatically get the new defaults on upgrade; users who customized those numbers keep their custom caps enabled.
- When a step limit *is* enabled and reached on Code, Shell, Chat, or Notebooks, the loop pauses in place without forcing a wrap-up call, releases its inference slot, and cleanly handles **Continue (+N)**, **Keep going (no limit)**, **Wrap up now**, **Cancel**, and **steering from the composer**.
- Identical consecutive tool-call loops (any tool), 2-step ping-pong loops, and 6-error streaks pause the turn with a clear reason on interactive tabs (and hard-stop on non-interactive turns), and `tryMalformedToolCall` / mid-answer `tryContinueOnLength` cannot loop indefinitely.
- Unattended jobs, delegated subtasks, and remote-guest turns continue to enforce their existing hard caps with all existing tests passing.
- `make check` passes cleanly.

## Decisions

- **Scope of surfaces** → All interactive tabs (Code, Shell, Chat, Notebooks) unified with tab-appropriate defaults; unattended jobs and subtasks stay hard-capped.
- **Behavior when a step limit is reached** → Pause-and-ask checkpoint across all interactive tabs (releasing inference slot; Continue +N / Keep going without limit / Wrap up now; no forced wrap-up unless chosen).
- **Default step-limit states** → Code & Shell unlimited (limit off by default); Chat 15 (25 deep research) & Notebooks 25 on by default.
- **Existing-user settings migration** → Migrate untouched legacy defaults to the new defaults, and preserve any user-customized value as enabled.
- **Stuckness / doom-loop detection** → Pause-and-ask (reusing the checkpoint UI) after a hint nudge on 3 identical consecutive tool calls across all tools, 3× 2-step ping-pong cycles, or 6 consecutive tool errors; also cap currently unbounded recovery nudges.
- **Cost/time caps & remote checkpoint UI** → Out of scope (non-goals); keep focused on step checkpoints + stuckness guards, with non-interactive/remote turns falling back cleanly to hard wrap-up.
- **Composer interaction while paused** → Typing and sending a message in the composer while paused resumes the loop immediately with that steering message delivered.
