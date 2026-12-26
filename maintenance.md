# Haruspex Maintenance Guide

This guide is the post-refactor map of the codebase. It describes what lives
where, the patterns to follow when adding code, and the build gates to run
before committing. Pair this with `CLAUDE.md` (conventions) and `plan/` (the
12-phase refactor that produced the current layout).

---

## 1. Repository layout

```
haruspex/
├── src/                     # SvelteKit 5 frontend (SPA, static adapter)
│   ├── routes/              # Top-level pages: chat (+page), settings, setup
│   ├── lib/
│   │   ├── agent/           # LLM agent — loop, tools, parser, system prompt
│   │   ├── components/      # Reusable Svelte components
│   │   ├── sandbox/         # Host-side uv Python sandbox frontend helpers
│   │   ├── stores/          # Svelte 5 runes-based state (.svelte.ts)
│   │   ├── api.ts           # Chat-completion HTTP client (llama-server)
│   │   ├── markdown.ts      # Markdown → HTML rendering
│   │   └── debugLog.ts     # In-memory ring for the Log Viewer
├── src-tauri/               # Tauri 2.x backend (Rust)
│   ├── crates/
│   │   └── haruspex-core/   # Headless Rust core (zero `tauri` dep): db, settings,
│   │                        # events, models, inference, agent, tools, chat,
│   │                        # shell, code, jobs (all 13 types), services, http_api
│   └── src/
│       ├── fs_tools/        # File read/write tools (13 modules)
│       ├── proxy/           # Web fetch/search backends (6 modules)
│       ├── server/          # llama-server sidecar lifecycle
│       ├── integrations/    # External services: email (IMAP), mcp/, dav/
│       ├── desktop/         # Screen capture (portal on Linux, xcap elsewhere)
│       ├── sidecar_util.rs # Shared sidecar primitives
│       ├── whisper.rs       # whisper-server sidecar
│       ├── tts.rs           # koko sidecar
│       ├── inference.rs     # Hardware detection + model recommendations
│       ├── models.rs        # Model catalog + downloader
│       ├── audio.rs         # Mic capture for STT
│       ├── db.rs            # SQLite conversation persistence
│       ├── app_log.rs       # In-process tee sink (stderr + ring buffer)
│       ├── sandbox_*.rs     # Host Python sandbox helpers (fetch/save/sync)
│       ├── links.rs         # OS open-file/url dispatcher
│       ├── lint.rs          # Python AST lint (offered to run_python)
│       └── lib.rs           # Tauri entry + command registration
├── audits/                  # 2026-05-14 refactor audits (kept for history)
├── plan/                    # 12-phase refactor plan (kept for history)
├── scripts/                 # dev-setup, build-sidecars, install-hooks, etc.
└── CLAUDE.md                # Per-project Claude conventions
```

---

## 2. The sidecar pattern

Three long-running processes ship as Tauri sidecars and expose HTTP APIs on
localhost:

| Sidecar          | Port | Source       | Purpose                        |
| ---------------- | ---- | ------------ | ------------------------------ |
| `llama-server`   | 8765 | llama.cpp    | LLM inference (OpenAI-compat)  |
| `whisper-server` | 8766 | whisper.cpp  | Speech-to-text                 |
| `koko`           | 3001 | Kokoros      | Text-to-speech (OpenAI-compat) |
| `pocket-tts`     | 3002 | Kyutai       | The voice of conversations     |

### `sidecar_util.rs` — what's shared

Every sidecar file (`server/mod.rs`, `whisper.rs`, `tts.rs`) consumes the
same primitives from `sidecar_util`:

- `kill_process_on_port(port)` — orphan reaper on startup
- `strip_ansi(line)` — strip color codes before log capture
- `push_log(buf, line)` — bounded ring buffer with ANSI strip
- `poll_health(client, url, timeout)` — wait until `/health` returns OK
- `http_client()` — shared `reqwest::Client` factory
- `SidecarStatus` — `{ Stopped | Starting | Ready | Error(String) }` enum,
  serialized as `{ type, message }` for the frontend
- `ports::{LLAMA, WHISPER, TTS}` and `timing::*` — magic-number-free
  configuration

### Adding a sidecar

1. Add a new `<name>.rs` (or `<name>/mod.rs` if it has helpers).
2. Reach for `sidecar_util` first; don't reimplement port-kill, ANSI strip,
   health poll, or the status enum.
3. Add a port constant to `sidecar_util::ports`.
4. Register Tauri commands in `lib.rs` (see Section 6).
5. Add a frontend store in `src/lib/stores/<name>.svelte.ts` that listens to
   the status event.

### Sidecar status state machine

`Stopped → Starting → (Ready | Error)`. The frontend reads `s.type === 'Ready'`
(matches the `#[serde(tag = "type", content = "message")]` shape). All three
sidecars use the same shape — don't introduce a fourth variant without
updating every consumer.

---

## 3. Agent loop

Every turn (Chat, notebook chat, Shell, Code, jobs) runs in `haruspex-core`'s
loop, `src-tauri/crates/haruspex-core/src/agent/`:

```
ChatTurnService / CodeTurnService / ShellTurnService / the job pipelines
  → HaruspexCore::run_agent_turn (core.rs)
      → run_agent_loop (agent/loop_driver.rs)   ← one model call per pass
          → iteration.rs                         ← tool batches, nudges, stuckness
          → ToolRegistry::execute (tools/registry.rs) ← native, host, MCP or window-hosted
      → forced_final.rs / final_answer.rs        ← the wrap-up at the step limit
```

The window starts a turn through a command (`chat_send_turn`,
`code_send_turn`, …) and follows its `CoreEvent`s: `stores/chat/coreDriver.ts`
and `stores/code/coreDriver.ts`. The shapes it shows and stores a turn in
(`SearchStep`, `AgentStopReason`, checkpoints, steering) are in
`src/lib/agent/turnTypes.ts`. Tools only the window can run (previews, the
editor, camera, video) are hosted for core turns by
`src/lib/delegates/hostedTools.ts`.

### Where to add what

- **New nudge / recovery heuristic** → `agent/nudges.rs`, read in
  `iteration.rs`.
- **A new native tool** → `tools/native/`, registered in
  `tools/registry.rs`; one the window must run → `WEBVIEW_HOSTED_TOOLS` in
  `hostedTools.ts`.
- **A prompt fragment** → `prompts/` in core.

---

## 4. Tool system

Most tools are native to core (`tools/native/`, see section 3). This
section covers the window's own tools in `src/lib/agent/tools/`: the ones
core hands to the window to run (`hostedTools.ts`), and the schemas the
window offers.

Each of these tools registers itself at module load. `tools/index.ts`
triggers the side-effect imports; from there `getToolSchemas()` filters and
`executeTool()` dispatches.

### Anatomy of a tool registration

```ts
import { rpc } from '#lib/ipc/rpc.ts';
import { labelArg, toolInvokeError } from '#lib/agent/tools/_helpers.ts';
import { registerTool } from '#lib/agent/tools/registry.ts';
import { toolResult } from '#lib/agent/tools/types.ts';

registerTool({
  category: 'fs',                  // 'fs' | 'web' | 'email' | 'sandbox' | 'other'
  requiresVision: false,           // hide when backend lacks vision
  schema: {
    type: 'function',
    function: {
      name: 'my_tool',
      description: '...',
      parameters: { /* JSON schema */ }
    }
  },
  displayLabel: labelArg('path'),  // see _helpers.ts
  async execute(args, ctx) {
    try {
      const result = await rpc.my_tool({ /* ... */ }); // typed, from rpc_manifest.rs
      return toolResult(result);
    } catch (e) {
      return toolResult(toolInvokeError('my_tool', e));
    }
  }
});
```

### `_helpers.ts` — what's already factored

- `labelArg(key)` — replaces the `displayLabel: (args) => (args.X as string) || ''`
  boilerplate. Always use this for single-arg labels.
- `toolInvokeError(name, e)` — uniform error string for failed Tauri invokes.
- `proxyFetch(url, caller)` — shared web-fetch wrapper used by `fetch_url`,
  `research_url`, etc.
- `runSubAgent(messages, maxTokens, signal)` — spawn a focused sub-agent
  (currently used by `research_url`).

### Filter rules (registry.ts)

Tools auto-filter based on context:

| Category   | Gating                                      |
| ---------- | ------------------------------------------- |
| `fs`       | working directory must be set               |
| `web`      | always available                            |
| `email`    | at least one enabled email account          |
| `sandbox`  | `settings.sandboxEnabled === true`          |
| any        | `requiresVision: true` hidden on text-only  |
| (special)  | `fetch_url` hidden in `deepResearch` mode   |

### Adding a tool

1. Choose the right file: `fs-read.ts`, `fs-write.ts`, `web.ts`, `email.ts`,
   `sandbox.ts`. Create a new file only if the tool genuinely doesn't fit.
2. Use `labelArg()` for the displayLabel where the label is a single arg.
3. Wrap failing Tauri invokes with `toolInvokeError()`.
4. If the tool returns an image, push to `ctx.pendingImages` (cap at
   `MAX_PENDING_IMAGES` for non-vision-dedicated tools).
5. If the tool writes a file, follow the `writeExecutor` pattern in
   `fs-write.ts` (handles conflict resolution + thumbnail attachment).
6. Test in `src/lib/agent/<file>.test.ts`. Tests are co-located.

---

## 5. File-format builders (`fs_tools/`)

The 5625-LOC `fs_tools.rs` monolith was split into 13 modules. Pick the
right one when adding code:

| Module             | Purpose                                              |
| ------------------ | ---------------------------------------------------- |
| `path.rs`          | Workdir resolution + path safety (`resolve_in_workdir`, `refuse_if_exists`, `workdir_path`) |
| `text.rs`          | Plain-text read / write / append                     |
| `images.rs`        | PNG/JPEG load, EMU/cm conversion, markdown image refs|
| `markdown_inline.rs` | Headings, XML escaping and standalone image lines for docx/odt |
| `pdf_read.rs`      | PDFium + pdf-extract fallback for `fs_read_pdf`      |
| `pdf_write.rs`     | Writes a PDF built in the frontend (`src/lib/documents/`, pdfmake) |
| `docx.rs`          | OOXML word document builder                          |
| `odt.rs`           | OpenDocument text builder                            |
| `pptx.rs`          | OOXML PowerPoint builder (`build_pptx` + 11 part writers + `ImageIndex`) |
| `odp.rs`           | OpenDocument presentation builder                    |
| `xlsx.rs`          | `XlsxSheet` reader + writer                          |
| `download.rs`      | URL-to-file download with proxy support              |
| `mod.rs`           | Module declarations + the test suite                 |

### Adding a new file format

1. Create `fs_tools/<format>.rs`. Use `pptx.rs` as a reference — it's the
   most complete example of an OPC/OOXML builder.
2. Reach for shared helpers first:
   - `path::resolve_in_workdir` for any user-supplied relative path
   - `images::{load_markdown_images, image_pixel_dimensions, MAX_DOC_IMAGE_WIDTH_EMU}`
     for image embedding
   - `markdown_inline::{parse_inline_markdown, ascii_fold_for_pdf,
     format_table_as_monoblock}` for prose rendering
3. Decompose large builders into per-OPC-part helpers (`write_<part>`),
   following the `build_pptx` shape. Aim for the top-level builder to be
   ≤ 80 LOC of "compose the parts" logic.
4. Add `pub mod <format>;` to `mod.rs` and tests inside `mod tests { }`.
5. Register the Tauri command in `lib.rs` using a full module path:
   `fs_tools::<format>::fs_write_<format>` (re-exports break
   `generate_handler!` — see Section 6).

### When to extract a helper

When you find yourself writing the third copy of "load image bytes, decide
DPI, compute EMU dimensions", lift it into `images.rs`. The audit that
drove this refactor flagged ~12 such duplications; the rule is **three
strikes**, then extract.

---

## 6. Tauri command registration

`lib.rs` registers every Tauri command in `command_groups! { … }`: groups
by domain, each `name_group [ path, … ]`. Each group gets its own
`tauri::generate_handler!` in its own `#[inline(never)]` function, and one
dispatcher picks the group by command name (`src-tauri/src/command_groups.rs`),
so no one function grows with every command (#1515). Add a command to the group of its domain;
keep the block to plain entries, since `build.rs`, `capabilities_test.rs` and
`scripts/check-ipc.mjs` read it as text.

`generate_handler!` expects `__cmd__<name>` shims at the **exact path** you list. This
caught us in phase 02:

- ✗ `pub use path::fs_list_dir; … generate_handler![fs_list_dir]` — fails
  because `pub use` doesn't re-export the macro-generated shim.
- ✓ `generate_handler![fs_tools::path::fs_list_dir]` — full path works.

**Rule**: always use the full module path inside `generate_handler!`. Don't
re-export commands.

### Calling a command from the window

Add the command to `typed_commands!` in `src-tauri/src/rpc_manifest.rs`,
with `#[ts(export)]` types for its arguments and result, and run
`./scripts/export-ipc-types.sh`. That writes a typed `rpc.<command>()`
wrapper into `src/lib/ipc/rpc.ts`. The wrapper calls `invoke` in the desktop
window and `POST /api/v1/rpc/<command>` in a browser; the browser call works
only when core's `http_api/rpc_dispatch.rs` handles the command.

Raw `invoke()` is legacy. `scripts/check-ipc.mjs` counts the raw calls and
fails CI when the count is above `RAW_INVOKE_LIMIT`, or below it: a change
that removes raw calls lowers the limit to the new count.

---

## 7. Proxy / web backends

`proxy/` handles all outbound HTTP — search, fetch, image search. Six
modules:

| Module       | Purpose                                              |
| ------------ | ---------------------------------------------------- |
| `bypass.rs`  | NO_PROXY parsing + suffix/CIDR matching              |
| `extract.rs` | HTML → readable text (readability heuristic)         |
| `paywall.rs` | Heuristic paywall signal detection                   |
| `search.rs`  | Brave / DuckDuckGo / Mojeek / SearxNG HTML parsers + rotation |
| `images.rs`  | Wikimedia Commons image search + page image extraction|
| `mod.rs`     | Public commands (`proxy_fetch`, `proxy_search`, …) + tests |

### Adding a search backend

Currently a sum-type (`SearchProvider` enum + per-engine `parse_*_html`
functions). The SearchBackend trait extraction was deferred — when adding
a fifth engine, weigh extracting the trait vs. adding one more arm. If you
do extract:

1. Trait lives in `search.rs`. Each engine becomes a `pub struct` impl.
2. `proxy_search` switches on the settings provider, builds the right
   struct, calls `fetch_and_parse()`.
3. Keep the `parse_<engine>_html` functions as free helpers so tests don't
   need to instantiate the strategy.

### Paywall detection

`paywall.rs::detect_paywall_signal` — extend the patterns here. The tool
side (`web.ts`) uses `paywallErrorMessage()` to format the model-facing
message; don't duplicate that string.

---

## 8. Settings UI

`settings/+page.svelte` is the host. Section components live in
`src/lib/components/settings/`. Phase 09 extracted:

- `EmailSection.svelte` — account CRUD + provider preset loading
- `ModelsSection.svelte` — model catalog with live download progress

### Adding a settings section

1. Create `components/settings/<Name>Section.svelte`.
2. Read/write settings via `getSettings()` / `setSettings()` from
   `#lib/stores/settings` — no prop drilling.
3. Mount it from `settings/+page.svelte` inside the existing layout grid.
4. Don't add a new section directly to `settings/+page.svelte` — every
   new setting that owns more than ~30 LOC of UI becomes its own component.

`settings/+page.svelte` is still 1258 LOC; further splits (search,
inference backend, proxy, sandbox) are deferred follow-up work.

---

## 9. Modal components

`Modal.svelte` and `ModalButton.svelte` (under `components/`) are the shared
backdrop + dialog + variant-styled-button primitives. Consumed by
`FileConflictModal.svelte` and `SandboxApprovalModal.svelte`.

**Rule**: any new modal builds on `Modal` + `ModalButton`. Don't hand-roll
backdrops, focus traps, or button hover states.

---

## 10. Logging

Two distinct sinks — pick the right one:

| Sink                                | Use for                                    |
| ----------------------------------- | ------------------------------------------ |
| `log::{info,warn,error}!` (Rust)    | Backend events — tee'd to stderr + Log Viewer via `app_log.rs` |
| `logDebug('<scope>', '<msg>', {…})` (TS) | Frontend events — Log Viewer ring buffer |
| `console.*` (TS)                    | Don't — invisible to the user once shipped |

`db.ts` uses `logDebug('db', '<fn> failed', { error: String(e) })` for all
catch-and-continue sites. Follow that pattern: silent swallow is a code
smell.

---

## 11. Persistence

| Store                   | Holds                                            |
| ----------------------- | ------------------------------------------------ |
| `db.ts`                 | Conversations, messages (SQLite via Tauri command)|
| `stores/settings.ts`    | User settings (localStorage)                     |
| `stores/chat.svelte.ts` | In-memory message list + streaming state         |
| `stores/server.svelte.ts` / `whisper`/`tts` | Sidecar status + ports     |
| `stores/setup.svelte.ts`| First-run wizard state                           |
| `stores/fileConflict.svelte.ts` / `sandboxApproval` | Modal queues       |
| `stores/jobs.svelte.ts` / `jobRuns.svelte.ts` | Job definitions + run history (SQLite) |

A new persistent record goes through `db.ts`. A new piece of session-only
state goes into a runes store. Settings go into the settings store. Don't
mix.

---

## 11a. Jobs (Phase 14)

The Jobs tab lets users author, schedule, and run multi-step prompt
pipelines unattended. Each step runs as a fresh agent conversation; the
previous step's final assistant text is auto-prepended to the next
step's prompt. No conversation history carries between steps — plays to
the 9B model's strength at single-objective prompts.

### Schema

Four tables, all in the app SQLite DB, all created by `db.rs`'s single
migration block. Snapshots into `job_run_steps` rather than FK-ing
`job_steps` so editing a job later doesn't rewrite past run history.

| Table           | Purpose                                                       |
| --------------- | ------------------------------------------------------------- |
| `jobs`          | One row per saved job (name, working_dir, auto_approve, schedule, next_due_at) |
| `job_steps`     | Ordered prompts that make up a job (job_id, ordering, prompt, deep_research)   |
| `job_runs`      | One row per run attempt (status, trigger, queued/started/finished, error)      |
| `job_run_steps` | Per-step record within a run (prompt_authored, prompt_rendered, status, output)|

### Execution flow

Every job type runs in `haruspex-core` (`src-tauri/crates/haruspex-core/src/jobs/`),
with or without a window open. The window only shows runs
(`src/lib/agent/jobs/runner.svelte.ts` follows `CoreEvent::JobProgress`).

```
Run now / schedule / email or GitHub trigger
   └─ JobRunner::run_now (jobs/runner.rs)
         ├─ plan_step_prompts — snapshots the steps into job_run_steps
         ├─ create_job_run — job_runs row (status 'queued')
         ├─ queue: one run per job, one per working folder, one in all under
         │  One run at a time or lean mode; the keep-awake hold while any run
         └─ dispatch_pipeline (jobs/pipelines/) — the type's pipeline, its turns
            through HaruspexCore, then the run's result and notebook save
```

One-shot turns that nothing saves (Home's draft reply, memory tidy, Code
session titles) go through `ChatTurnService::run_ephemeral` in
`chat/turn.rs`, not through the runner.

### Inference queue (`inference_queue.rs`)

Every chat, Shell, Code and job turn takes a ticket from core's FIFO
before it calls the model. Admission is per lane (the local
`llama-server`, or one remote server), and lanes never block each other.
A lane serializes unless Settings → Inference → Parallel streams raises
the local one, or a remote server serves requests in parallel (it then
gets the slot count the server reports). A Home card's job takes a
`background` ticket that gives way to everything else. The module header
has the details.

### Unattended turns (`tools/native/job_scope.rs`)

A job turn has nobody to ask. `JobTurnScope` holds its writes to the
job's folder (or a stage's `write_root`) and refuses a command that
reaches outside the project or looks destructive; when a person is there
(an attended run), it asks instead.

### Scheduler (`jobs/scheduler.rs`)

A 30 s ticker in core, started from the app's setup. Each tick:

1. `list_due_jobs(now)` — `WHERE schedule_kind != 'manual' AND next_due_at <= ?`
2. Skips a job paused by lean mode or, with the Home tab off, one nobody
   would see.
3. For each due job: computes the next `next_due_at` FIRST
   (`compute_next_due_at`), then queues the run. Recompute-first avoids a
   double-fire if a start is slow.

The `interval` branch skips ahead by missed periods when the app was
closed for a while, so the catch-up isn't a burst. The window shows the
next due time with its own copy, `computeNextDueAt` in
`src/lib/stores/jobs.svelte.ts`; keep the two in step.

### Crash recovery

`recover_orphan_runs()` (`db/runs.rs`) sweeps any `job_runs` row at
`queued` or `running` to `interrupted`, and any `job_run_steps` at
`running` to `cancelled`. The app calls it at start-up, before the
scheduler starts. Idempotent. `COALESCE`s preserve existing timestamps.

### What to read when modifying

- Adding a schedule kind → `Schedule` union + `scheduleToConfigJson` +
  `configJsonToSchedule` + `computeNextDueAt` (jobs.svelte.ts) +
  `JobScheduleField.svelte`, and `compute_next_due_at` in core's
  `jobs/scheduler.rs`, which is what actually fires the job.
- Changing what a step can do → snapshot fields land in
  `JobStepInput`/`JobStep` on both sides. `replace_job_steps` rewrites
  the whole step list — there's no per-step UPDATE.
- New per-job behavior flag (like `auto_approve_tools`) → schema column
  + JobInput + JobSummary + JobWithSteps + form control + thread into
  the runner. Lots of touch points; consider whether it can be a
  setting instead.

---

## 11b. Shell tab (Phase 15 / 16 / 17)

The Shell tab gives the user a real interactive terminal with a one-click
path to "ask the LLM about this." The PTY is owned in-process; the LLM
chat thread lives in a runes store; no SQLite involvement. Supported on
Linux, macOS (Phase 16), and Windows (Phase 17 — PowerShell 7 / Windows
PowerShell 5.1 over ConPTY, and WSL2 distros).

### Windows specifics (Phase 17)

- **Shell catalog + ShellKind.** A toolbar picker (`catalog.rs::enumerate_shells`,
  `<ShellPicker/>`) lists PowerShell variants + WSL2 distros (uninstalled greyed
  out). The picked `ShellSelection` (`kind.rs`: `Powershell{exe}` | `Wsl{distro}`)
  maps to a spawn command; Linux/macOS still resolve a plain shell path via the
  legacy `shell_override` string (selection = None).
- **PowerShell injection** (`winps.rs`): `pwsh -NoLogo -ExecutionPolicy Bypass
  -NoExit -Command ". '<haruspex.ps1>'"` — profile loads first, then our
  dot-source wraps `prompt` (OSC 133 A/B/D + OSC 7) and a PSReadLine Enter
  handler emits C+command. `-ExecutionPolicy Bypass` is process-scoped.
- **WSL bridge** (`wsl.rs`): `wsl -d <distro> -- bash --rcfile <wslpath>` where
  the wrapper (on the Windows fs, reached via the `/mnt/<drive>` automount)
  sources `~/.bashrc` then `haruspex.bash` through `tr -d '\r'` (CRLF-tolerant).
  Context is probed inside the distro (`uname`/os-release/`$HOME`/hostname).
- **fs tools + WSL** (documented limitation): the fs `*_absolute` tools run on
  the Windows host. A WSL cwd under `/mnt/<drive>` is translated to the Windows
  path (`require_absolute` → `normalize_wsl_mount`); a *native* distro path
  (`/home/…`) can't be reached and returns a clear error. OSC 7 also normalizes
  PowerShell's `/C:/…` → `C:\…`.
- **One-shot run_command** (`code_tools.rs`): routes through the session shell —
  `pwsh -Command` / `wsl -d <distro> --cd <cwd> -- bash -c` — not `cmd /C`. The
  default auto/PTY path drives the live shell instead.
- All Windows shell-outs use `CREATE_NO_WINDOW`. Scripts stay LF via
  `.gitattributes`. Teardown: `Session::drop` → `kill()` reaps the ConPTY child
  (`pwsh`/`wsl` relay). The Windows CI job (opt-in via the `windows-ci` label or
  manual dispatch) compiles + tests the `#[cfg(windows)]` branches.

### Module layout

```
src-tauri/src/shell/
  platform.rs     per-OS seam: default_shell / login_args / login_env /
                  capture_os / platform_supported, cfg-gated linux|macos|windows|other
  pty.rs          shell-binary + cwd detection, rcfile/ZDOTDIR/PowerShell/WSL
                  injection, layers platform login args/env onto the spawn plan
  catalog.rs      enumerate_shells() → picker entries (PowerShell + WSL2 distros)
  kind.rs         ShellSelection (Powershell|Wsl) → spawn spec
  winps.rs        PowerShell -Command dot-source invocation builder
  wsl.rs          /mnt path translation + in-distro context probe
  session.rs      portable-pty wrapper, reader thread, kill on Drop
  integration.rs  OSC 133 marker parser, output ring, capture_last_command
  context.rs      uname + platform::capture_os() + shell --version + history parse;
                  delegates to wsl.rs for WSL sessions
  mod.rs          Tauri commands + ShellManager state; shell_list_shells;
                  shell_platform_supported delegates to platform::platform_supported()

src-tauri/resources/shell-integration/
  haruspex.bash   OSC 133 A/B/C/D + OSC 7 emitters (also used inside WSL)
  haruspex.zsh    same for zsh (autoload add-zsh-hook)
  haruspex.ps1    same markers for PowerShell (prompt wrap + PSReadLine)

src/lib/shell/
  systemPrompt.ts  buildShellSystemPrompt — captured context + role
  riskyCommands.ts pattern matcher for visual risk badges

src/lib/components/shell/
  ShellTab.svelte   tab shell + toolbar + paste handler + tab key gating
  Terminal.svelte   xterm.js mount, output/exit listeners, ResizeObserver
  ChatSidebar.svelte collapsing right rail + thread + composer textarea

src/lib/stores/shell.svelte.ts
  runes-backed messages/streaming/sidebarOpen/ticket. Holds the active
  session binding (sessionId + SessionContext + getSelection) registered
  by Terminal.svelte. Both submitFromTerminal and submitChatMessage end
  up in submitShell, which sends the turn to core (`shell/turn.rs` in
  haruspex-core) and follows its events.
```

### Tauri commands

- `shell_spawn(cols, rows, shellOverride)` → `{ session_id, context }`
- `shell_write(session_id, data)` — pipes UTF-8 stdin into the PTY
- `shell_resize(session_id, cols, rows)`
- `shell_kill(session_id)` — also fired by `ShellManager::shutdown_all` on app exit
- `shell_get_context(session_id)` → `{ context, current_cwd }`
- `shell_get_recent_commands(session_id, limit)` → up to N most recent completed B→C→D cycles in chronological order, used by `submitChatMessage` to auto-attach context
- `shell_get_recent_history(session_id, limit)` → bash/zsh/fish history

### Adding a risky pattern

`src/lib/shell/riskyCommands.ts` is the only source. Append a
`{ label, description, test }` to `PATTERNS` and a positive +
boundary-negative case to `riskyCommands.test.ts`. The markdown
renderer picks it up automatically — no schema or registration step.

### Platform branches (where the per-OS work lives)

All platform-varying behavior is behind `shell/platform.rs`, cfg-gated into
`linux`, `macos`, and an `other` (Phase-17 Windows) module. Each exposes the
same four functions, so the rest of `shell/` is platform-agnostic. To add a
platform, implement that module — don't sprinkle `cfg!` through `pty.rs` /
`context.rs`.

- **default_shell()** — `/bin/bash` (linux), `/bin/zsh` (macos, the platform
  default since 10.15). Used only as the fallback when neither the user
  override nor `$SHELL` resolves.
- **login_args(shell)** — macOS GUI apps inherit a minimal `launchd` PATH, so
  the shell is launched as a *login* shell (`-l`) to run `/etc/zprofile` →
  `path_helper` and the user's login rc, matching Terminal.app. zsh gets
  `-l`; **bash does not**, because a login bash ignores `--rcfile` and would
  drop our OSC 133 hook.
- **login_env(shell)** — complements `login_args`: for a shell we *didn't*
  launch login (macOS bash), PATH is seeded by probing `<shell> -lc 'printf
  %s "$PATH"'` once at spawn so Homebrew tools resolve. Empty on linux.
- For login zsh, `pty.rs::plan_zsh` also writes `.zprofile`/`.zlogin` shims
  into the temp `ZDOTDIR` that source the user's real login files (the
  interactive OSC 133 hook stays in the temp `.zshrc`).
- **capture_os()** — linux parses `/etc/os-release`; macOS reads `sw_vers`
  (`distro_name = "macOS"`, `distro_version = "<ProductVersion> (<Build>)"`).
  `kernel` (`uname -r`), shell, history, and hostname are captured the same
  way everywhere in `context.rs`.

### shellMode tool dispatch

The Shell agent runs with `LoopContext.shellMode = true`. That waives
the workingDir guard on fs tools (registry.ts) and makes
`tools/fs-read.ts` dispatch to the parallel `*_absolute` Tauri commands
defined in `fs_tools/absolute.rs`. The chat agent never sees `shellMode
= true`, so chat-mode fs reads stay workdir-restricted.

### Shell integration scripts

Bash gets a generated `--rcfile <temp>` that sources `~/.bashrc` then
the bundled `haruspex.bash`. Zsh gets a `ZDOTDIR` pointing at a temp
dir whose `.zshrc` sources the user's real `.zshrc` then the bundled
`haruspex.zsh`. Both temp dirs are owned by the `Session` and removed
in `Drop`. Unknown shells (fish, nu) fall back to passthrough — they
still work as terminals; only smart-default capture is lost (selection
still works).

When debugging "the markers aren't firing":
1. `cat /proc/<pid>/environ | tr '\0' '\n' | grep -i HSP` — is the
   integration script's `__HSP_INTEGRATION_LOADED=1` set?
2. Add `echo "PROMPT_COMMAND=$PROMPT_COMMAND" >&2` inside `haruspex.bash`
   and look for `__hsp_precmd` in there.
3. Hex-dump the PTY output buffer (briefly add `eprintln!` next to
   `integration::ingest`) and look for `\x1b]133;` literals.

### Global media hotkeys (Phase 15 follow-up)

Three function keys are wired at the layout level (`+layout.svelte`'s
`onGlobalKeydown` / `onGlobalKeyup`) so they fire regardless of which
tab is active and which child element has focus:

| Key | Action                                                 | Notes                                                    |
| --- | ------------------------------------------------------ | -------------------------------------------------------- |
| F1  | Toggle assistant sidebar (Shell tab only)              | Handled inside `ShellTab.svelte` via `toggleShellSidebar`. |
| F2  | Hold to record; release transcribes + sends            | Routes the text to `submitChatMessage` (Shell) or `sendMessage` (Chat) based on `getActiveTab()`. |
| F3  | Toggle read-aloud of the most recent assistant message | Reads the active tab's last assistant turn via `toggleTts`. |

Audio dispatch goes through two shared runes modules so the on-screen
buttons and the hotkeys can't double-trigger the Rust singletons:

- `src/lib/audio/voiceCapture.svelte.ts` — `startVoiceCapture`,
  `stopAndTranscribe`, `getVoiceCaptureStatus`,
  `isVoiceCaptureActive`. Owns the whisper-server warm-up dance.
  `MicButton.svelte` is now a thin wrapper around this.
- `src/lib/audio/ttsControl.svelte.ts` — `toggleTts`, `isTtsPlaying`,
  `isTtsInitializing`, `stopTts`. Owns the koko-server init + the
  500 ms `tts_is_playing` poll. `SpeakerButton.svelte` wraps this.

### Paste action

The markdown renderer emits a `Paste` button alongside Copy for any
fenced code block tagged `bash` / `sh` / `shell`. The button dispatches
`document.dispatchEvent(new CustomEvent('hsp-shell-paste', { detail }))`.
`ShellTab.svelte` listens while mounted and writes the bytes to the
PTY via `shell_write` (trailing `\n` stripped so paste never
auto-executes), then focuses the terminal. The button is hidden via
`body:not(.shell-tab-active) .paste-btn { display: none }` outside the
Shell tab.

### Resource bundling

`tauri.conf.json` ships `resources/shell-integration/*` so the
integration scripts are available alongside the AppImage / .deb / .rpm
artifacts. The resolver in `shell/mod.rs::integration_dir` tries the
bundled layout, then a dev fallback that points at the source tree.

---

## 11c. Agentic memory (embeddings)

`src-tauri/src/memory/` owns on-device embeddings; `db/memories.rs` owns
storage and search; `db/memory_commands.rs` is the IPC surface. Plan:
`plan/archive/agentic-memory/`.

**The `ort` build-time download.** `fastembed` pulls in `ort` (ONNX
Runtime). Its `ort-download-binaries-rustls-tls` feature fetches a
prebuilt static archive (~90 MB) from `ort.pyke.io` into
`~/.cache/ort.pyke.io/` on first build and links it **statically** — so
there is no `.so` to bundle and nothing to add to
`scripts/link-sidecar-libs.sh`. The cost is that a clean build machine
(CI included) needs network access to that host, alongside crates.io.

**Measured cost: +30.3 MB on the release binary** (52.2 → 82.5 MB,
2026-08-21, x86_64 Linux). Paid by every user whether or not they enable
memory, because the runtime is linked in rather than loaded on demand.
Accepted deliberately: it keeps the build a single artifact, and it is
small against an install that already carries three sidecars and a
~5.7 GB model. If it ever needs to come back down, `ort`'s
`ort-load-dynamic` feature ships `libonnxruntime.so` as a bundled
resource instead — a pure packaging change that nothing above
`memory/embedder.rs` can observe.

**TLS features matter.** fastembed's defaults use `native-tls`, which
would drag OpenSSL into a tree that is rustls end to end (reqwest,
tokio-rustls, lettre). The dependency is declared with
`default-features = false` and the rustls variants; `image-models` is off
too, since only text embedding is used.

**The model is not the archive.** The ONNX Runtime above is the engine,
linked at build time. The BGE-small-en-v1.5 *weights* (~65 MB, the quantized build) are
downloaded at runtime from Hugging Face into
`<app_data>/models/embeddings`, and only ever from the explicit consent
flow — `embedder::embed` fails rather than fetching them. `HF_HOME`
overrides that cache dir inside fastembed, so `model_present` honours it
too or the check and the loader would disagree.

**Everything here is CPU-bound.** Embedding runs inside `spawn_blocking`
in every command. See §9's arboard note: blocking the main thread freezes
WebKitGTK.

**Where the pieces live.** Rust: `memory/` (embedder + cosine + BLOB
codec, no `db` imports), `db/memories.rs` (storage and brute-force
search), `db/memory_commands.rs` (IPC). TypeScript: `agent/memory/` —
`extraction.ts` (what gets recorded), `scheduler.ts` (when), `recall.ts`
(what comes back), `extractionPrompt.ts` (the distillation prompt).
`stores/memory.svelte.ts` owns the global switch and model status.

**Two gates, and both must hold.** `memoryActive()` = the setting AND the
model on disk. Settings sync onto a fresh machine carries the flag but
not the weights, so the flag alone is not a capability. Per chat,
`conversations.memory_enabled` is the incognito column, checked in Rust
on every extraction and recall — remote web-chat threads are created with
it off (D3).

**Trust boundary.** Extraction reads `user` and `assistant` turns only.
A transcript also holds tool results — web pages, files, emails — and a
page saying "remember X" must never be able to write to the user's
memory. `collectNewTurns` is the guard; the prompt repeats it.

**Tuning constants, all in one place each.** Dedupe threshold (0.90) and
the transcript cap live in `extraction.ts`; the recall floor (0.55), k
(6) and the context-scaled token budget live in `recall.ts`; the recency
half-life and floor live in `memory/mod.rs`. Changing the *embedding
model* means changing `EMBEDDING_MODEL_NAME` too — search filters on it,
so old rows go quiet instead of being compared across embedding spaces.

---

## 11d. Integrations: MCP, DAV, screen capture

Plan: `plan/archive/integrations-expansion/`, with the record of what was actually
verified in `verification.md`.

### Bundled runtimes

`node` and `uv` ship as `externalBin` sidecars so a user never needs a terminal
to install an MCP server. `runtimes.rs` resolves them; npm lives beside node in
`src-tauri/binaries/node-modules/`.

**The CI trap.** `tauri-build` validates every `externalBin` and every
`bundle.resources` path *at compile time*, so a CI job that does not create stub
files for them fails the whole Rust build with a message that does not obviously
point at the missing file. Both `ci.yml` jobs create stubs for `node`, `uv` and
`node-modules/`. Adding another bundled runtime means adding it there too.

`libxcb1-dev` is a build dependency on Linux, for the X11 screen-capture
fallback. It is in both workflows and in the README's per-distro lists.

### MCP process lifecycle (`integrations/mcp/`)

- `process.rs` owns spawn/stop and the registry of running servers.
  **Nothing auto-restarts** — a server that crashes at startup would otherwise
  spin, and the restart path is `stop` then `start`.
- `orphans.rs` is the reason a crashed app does not leave children behind. Every
  spawn is recorded to a small registry file with its pid *and its program*, and
  the next launch sweeps it. The program check is load-bearing: pids are
  recycled, and killing a recycled pid means killing something that is not ours.
  `command_matches` is what makes that safe, and it is tested with a recycled-pid
  case — do not "simplify" it to a bare pid check.
- Backend outlives frontend during `make dev`, so a reload finds servers already
  running. `start` adopts a server that is already `Ready` rather than erroring;
  the adopt path probes status rather than matching on an error string.

### DAV (`integrations/dav/`)

`client.rs` is shared by CalDAV and CardDAV — the verbs and the multistatus
shape are identical, and `discovery.rs` is written once and parameterised by
`Protocol`. Two things worth knowing before editing:

- **Match on the XML local name, never the prefix.** Servers bind `DAV:` to
  `d:`, `D:` or a default namespace, and Nextcloud, Fastmail and iCloud all
  choose differently.
- **Text is accumulated across entity references, not taken from the first
  event.** quick-xml reports `&amp;` as its own event, splitting character data
  around it. Keeping only the first piece silently truncated every calendar at
  its first "Bob & Alice sync". The reader therefore does **not** trim text;
  values are trimmed once, whole, when the response closes.

vCard is parsed in `vcard.rs` rather than through the `ical` crate, deliberately:
that crate rejects vCard 2.1's bare type parameters (`TEL;CELL;VOICE:`) and
raises the error for the whole card, so the contact vanishes.

### Screen capture (`desktop/`)

Never polled, and a test reads the module's own source — every platform file,
including the ones the current build does not compile — and fails if a timer,
interval or `spawn(` appears. If you need concurrency here, that test is the
conversation to have first.

Linux goes through the XDG portal on Wayland and X11 alike; the portal's picker
is the user-initiated guarantee. macOS and Windows go through `xcap`, which is
**not** used on Linux because there it pulls in pipewire and libwayshot.

---

## 12. Conventions (the rules to internalize)

- **Conventional Commits required** — release-please parses every commit
  to compute versions and changelog. Prefix: `feat:` / `fix:` / `refactor:`
  / `docs:` / `chore:` / `ci:`. Add a scope when meaningful:
  `refactor(loop): …`.
- **Pre-commit hook** runs `npm run format:check`. Run `npm run format`
  before committing or the hook blocks you.
- **Tabs for indentation, single quotes, no trailing commas** (Prettier).
- **Rust: 4-space indent, 100-char line width** (`cargo fmt`).
- **Tests co-located**: `foo.ts` → `foo.test.ts`.
- **Svelte 5 runes mode everywhere** — `$state`, `$derived`, `$effect`,
  `$props`. Don't reach for legacy stores or `export let`.
- **SvelteKit SPA mode** — SSR disabled, `fallback: 'index.html'`. Don't
  add `+server.ts` or `+page.server.ts`.
- **No comments unless the WHY is non-obvious.** Identifier names already
  explain the WHAT.
- **UI copy: one short sentence per section.** No exposition, no sales
  language. Extra detail goes in a `title` tooltip. Name the settings path
  ("Settings → Network"), and make sure the name matches what the UI actually
  calls it.
- **Never hand a `$state` proxy to a settings setter.** `structuredClone`
  throws `DataCloneError` on a proxy, and a throw inside a Svelte template
  aborts the render — the symptom is a settings panel that silently stops
  navigating. `stores/settings.ts` snapshots on every write; use its exported
  `snapshot()` in place of `structuredClone`.

---

## 13. Build gates

Run these before every commit; CI runs the same matrix.

```bash
npm run format        # Run first — pre-commit hook checks this
npm run check         # svelte-check + tsc
npm run lint          # ESLint (0 errors expected)
npm run test          # Vitest
npm run build         # Production frontend build

# Rust (from repo root via manifest path, or cd src-tauri/)
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml
```

**Always use `--all-targets`** for clippy — without it, test-only unused
imports slip through and fail CI.

For full smoke testing:

```bash
GDK_BACKEND=x11 npm run tauri dev
```

---

## 14. ESLint warnings — when to add vs. defer

Phase 12 added complexity guardrails as **warn-level** rules:

| Rule                      | Threshold                |
| ------------------------- | ------------------------ |
| `complexity`              | 15                       |
| `max-depth`               | 4                        |
| `max-lines-per-function`  | 80 (skips blanks + comments) |
| `max-lines`               | 400 (skips blanks + comments) |

Exemptions: `.svelte` files (markup + style inflate counts), `*.test.ts` /
`*.test.js` (describe/it callbacks are naturally long).

**The 30 warnings as of phase 12 are pre-existing sites whose splits were
deferred.** They include:

- `chat.svelte.ts` (810 LOC, sendMessage 118 LOC)
- `settings.ts` (484 LOC)
- `setup.svelte.ts` (runTestQuery 130 LOC + complexity 33)
- `python.worker.ts` (846 LOC — Pyodide bridge)
- `workerManager.ts` (490 LOC — sandbox protocol dispatch)
- `+page.svelte` (662 LOC), `settings/+page.svelte` (1258 LOC), `setup/+page.svelte` (677 LOC)

**Rule**: don't make these worse. A new function over 80 LOC or a new file
over 400 should justify itself in the PR description. A new warning in a
previously-clean file is a regression — either fix it or add an inline
`// eslint-disable-next-line max-lines-per-function -- <reason>` with a
real reason.

---

## 15. Deferred refactor work

These are documented in `plan/phase-12-polish.md` (sub-phases 12f–12h) and
in earlier-phase commit messages. None is blocking; tackle when you're
already in the area.

- **`setup/+page.svelte` split** (12f) — five-step wizard
  (welcome/hardware/download/test/chat). Each `if (currentStep === 'foo')`
  block becomes a `<XStep>` component under `components/setup/`.
- **`chat.svelte.ts` split** (12g) — only if fan-in justifies it
  (`grep -rnE "from '#lib/stores/chat'" src | wc -l ≥ 5`). Target:
  `state.svelte.ts` + `actions.ts` + `persistence.ts` + `index.ts`.
- **`attachThumbnailIfImage` helper** (12h) — extract the `IMAGE_EXT_RE`
  check + `invoke('fs_read_image')` that appears in both `fs-read.ts` and
  `fs-write.ts`.
- **`SearchBackend` trait** — only if a fifth search engine lands.
- **`output_reader` extraction in `server/mod.rs`** — phase 11 deferred
  the rest of the supervisor loop.

---

## 16. Where to find historical context

- `audits/code-duplication-2026-05-14.md`, `code-complexity-…`,
  `design-patterns-…` — the 3 audits that drove the refactor. R-N / C-N /
  P-N citations in commit messages refer to these.
- `plan/refactor-plan.md` and `plan/phase-NN-*.md` — the 12-phase plan
  with per-phase test prompts. Future audits should follow the same shape.
- Branch `refactor/phase-01-sidecar-utils` (PR #39) — 15 commits, each
  scoped to a single phase. Use `git log --oneline main..HEAD` from that
  branch (or read the merge commit on `main` afterward) to see the
  full sequence.

---

## 17. When the codebase grows again

The next refactor cycle should:

1. Generate fresh audits (duplication / complexity / design-patterns).
2. Compare against the phase-12 baselines (warnings list above).
3. Promote any sub-phase from Section 15 if it's no longer optional.
4. Update this file with the new layout.

Aim to never let a single file exceed 1000 LOC outside the documented
exceptions (`chat.svelte.ts`, `+page.svelte` files, `python.worker.ts`).
The audit / plan / phase workflow scales.
