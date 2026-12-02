# MCP Session Access Control — Project Overview

## Problem

Every enabled MCP server in Haruspex is currently exposed globally to every Chat turn (outside Lean mode), every Code session (including read-only sessions and delegated subtasks), every Shell Full Access turn, and every un-allowlisted background job. There is no way to scope which surfaces or coding sessions may see or call a given server's tools.

This creates three problems for users who configure multiple MCP servers from the catalog (e.g., GitHub, Playwright, Blender, Godot, Notion, Google Drive, Linear, Sentry, Suno):

- **Blast radius and irrelevant tools:** A coding session in an unrelated repo can still see and invoke Notion, Suno, or a running Blender/Godot bridge; a casual Chat turn can invoke Sentry or Linear; and non-agent features like Home's GitHub cards or Code's PR badge force the GitHub MCP server to stay enabled for every agent turn too.
- **Un-deferred context bloat and tool-selection degradation:** Deferred tool loading (`load_tools`) is disabled for ≤12B models (under `auto`), `deferTools: off`, Shell Full Access (`shellMode: true`), and Code subtasks (`subtask: true`). On all of those paths, every enabled MCP tool's full JSON schema ships on every request, hurting tool selection and wasting context.
- **Boundary leaks:** Read-only Code sessions can still see non-read-only MCP tools, delegated subtasks can trigger interactive approval modals despite promising not to prompt the user, and unattended background jobs without an allowlist inherit Chat's MCP tools.

## Goals

- Keep **`Settings → MCP servers` as the master control** for server installation, authentication, process lifecycle, master enable/disable, and per-tool switches, without breaking direct non-agent consumers (Home GitHub cards, GitHub requests, Code PR badge / watch / auto-fix).
- Add **per-server default surface controls** (`Chat`, `Code`, `Shell`) directly on each server card in `Settings → MCP servers`, defaulting to `Chat: on`, `Code: on`, `Shell: off` for both migrated existing servers and newly added servers.
- Add **per-session MCP server toggles in Code sessions** inside the header's `Extras` menu (`ExtrasMenu.svelte`), showing all master-enabled servers (including ones with `Code` default unchecked), defaulting to the `Code` surface defaults, persisted per session, inherited on fork, resettable via `Use defaults`, and applying from the next turn.
- Tighten access boundaries across surfaces:
  - **Shell:** MCP exposure applies to **Full Access only**; Read-only Shell continues to expose no MCP tools.
  - **Read-only Code sessions:** Users can still configure MCP servers in `Extras`, but only tools annotated `readOnlyHint: true` are offered and executable.
  - **Code subtasks (`delegate`):** Exclude MCP tools from subtasks (fixing un-deferred schema bloat and interactive prompt contradictions) while keeping helper-backed profiled subtasks such as `delegate_3d` untouched.
  - **Non-interactive background jobs:** Exclude MCP tools from unattended turns unless explicitly named in a `toolAllowlist`.
- Enforce session and surface MCP access at **both** schema generation (`getToolSchemas` / `resolveTurnTools`) and tool execution (`runTool`) so a server toggled off mid-session cannot be called via history-cached or hallucinated tool names.
- Keep `CONNECTED INTEGRATIONS` (system prompt), deferred `MORE TOOLS` families, and `McpToolList.svelte` tool-budget warnings accurate with respect to the new surface controls.

## Non-goals

- No coarse global MCP kill switches in `Settings → Chat`, `Settings → Shell`, or `Settings → Code`.
- No per-conversation MCP overrides in Chat and no per-tab MCP overrides in Shell (Chat and Shell follow `Settings → MCP servers` directly).
- No per-tool checkboxes inside Code's `Extras` menu (per-tool enablement remains exclusively in `Settings → MCP servers`).
- No MCP picker in `NewSessionDialog.svelte` (new Code sessions start with the `Code` defaults and are adjusted in `Extras`, matching `Helpers`).
- No lazy or on-demand server process startup/shutdown driven by surface or session checkboxes (the master `Enabled` toggle in `Settings → MCP servers` remains the sole process lifecycle control).
- No catalog-defined per-entry default surface overrides (all new servers start with `Chat: on`, `Code: on`, `Shell: off`).
- No `Extras` menu support on remote-peer sessions (`RemoteCodeSession` keeps `capabilities.helpers = false` and follows host defaults).

## Users & primary flow

1. **Configure a server once in `Settings → MCP servers`:** The user installs/enables a server (e.g., GitHub, Playwright, Blender, Notion) and curates its per-tool switches as today. On the same server card, they check or uncheck which surfaces see it by default: `Chat`, `Code` (default for new sessions), and `Shell` (Full access). A short note makes clear that Home cards and PR badges continue to use GitHub directly regardless of these switches.
2. **Use Chat or Shell:**
   - A Chat turn exposes only master-enabled servers with `Chat` checked (and remains off in Lean mode).
   - A Shell Read-only turn exposes no MCP tools. A Shell Full Access turn exposes only master-enabled servers with `Shell` checked.
3. **Customize a Code session via `Extras`:**
   - A new Code session starts following the `Code` defaults from `Settings → MCP servers` (`mcpServers = null`).
   - In the session header, the user opens `Extras: N ▾`, sees both **Helpers** and **MCP servers** (listing every master-enabled server, even ones whose `Code` default is off), and toggles individual servers on or off for this session.
   - Changes take effect on the next turn (preserving prompt/KV-cache stability mid-turn). Clicking `Use defaults` resets the session back to following Settings.
   - If the user toggles a server off mid-conversation, both schema offering and `runTool` execution immediately reject calls to that server on the next turn.
   - Forking a Code session preserves its MCP selection (just as it preserves `helpers`).

## Constraints

- **Master invariant:** A server disabled (or incomplete setup) in `Settings → MCP servers` is never offered or executable in any session, even if a Code session previously saved its id in its per-session list.
- **Non-agent direct MCP paths untouched:** `src/lib/home/github.ts`, `src/lib/github/requests.ts`, `src/lib/code/pr.svelte.ts`, and `src-tauri/src/code_tools/github_pr/mcp.rs` must continue calling the GitHub MCP server whenever it is master-enabled, independent of `Chat` / `Code` / `Shell` switches.
- **Helper-backed delegates preserved:** Excluding `category === 'mcp'` from `subtaskExcludes` must not affect `delegate_3d` or future helper-backed profiled subtasks, which use `subtaskHelpers` and explicit `toolAllowlist`.
- **IPC contract & schema migration:** Adding fields to `McpServerConfig` (Rust `ts-rs`) and `code_sessions` (SQLite + `CodeSessionRow` / `CodeSessionMetaPatch`) requires regenerating `src/lib/ipc/gen/*.ts` and `src/lib/ipc/commands.ts` via `scripts/export-ipc-types.sh`, with backward-compatible defaults for existing settings JSON and SQLite databases.
- **Architecture & lint guards:** Keep `src/lib/agent/tools/` free of `stores/chat.svelte` imports, keep TypeScript modules under ESLint `max-lines` (400) / `max-lines-per-function` (80) / `complexity` (15), and pass `make check` cleanly (zero Clippy warnings).

## Success criteria

- Disabling `Chat`, `Code`, and `Shell` on an enabled GitHub MCP server hides its tools from all Chat, Code, and Shell turns while Home's GitHub cards and Code's PR badge continue working normally.
- Upgrading from an existing settings file migrates every configured MCP server to `Chat: on`, `Code: on`, `Shell: off` with no errors or data loss.
- Opening a Shell tab in Read-only mode exposes no MCP tools; switching it to Full Access exposes only servers with `Shell` checked (and none by default).
- Opening a Code session's `Extras` menu lists all master-enabled MCP servers, reflects `Code` defaults until customized, persists overrides across restarts and forks, and resets cleanly via `Use defaults`.
- Toggling a server off in a Code session's `Extras` menu removes its tools from the next turn's schemas and `MORE TOOLS` index, and causes `runTool` to refuse any forced/hallucinated call to that server's tools.
- A read-only Code session only sees and can execute `readOnlyHint: true` tools from its enabled MCP servers.
- Delegated Code subtasks (`delegate`) receive zero MCP tools, while `delegate_3d` continues to receive its 3D helper tools (`check_3d`).
- Unattended non-interactive background jobs without a `toolAllowlist` receive zero MCP tools.
- `make check` passes with full unit/component test coverage for Rust persistence/config, tool filtering/execution gates, settings UI, and `ExtrasMenu`.

## Decisions

- **Where per-server surface defaults live** → Directly on each server card in `Settings → MCP servers` (`Chat` / `Code` / `Shell` checkboxes), with no coarse kill switches in `Settings → Chat`, `Settings → Code`, or `Settings → Shell`.
- **Default surface access on upgrade and for new servers** → Both migrated existing servers and newly added servers default to `Chat: on`, `Code: on`, `Shell: off`.
- **Shell tab MCP scope** → Shell Full Access only; Read-only Shell continues to expose no MCP tools.
- **Code subtasks (`delegate`) MCP access** → Exclude MCP tools from subtasks, while keeping helper-backed profiled subtasks (such as `delegate_3d` accessing `check_3d`, and any future helpers following that pattern) intact.
- **Read-only Code sessions MCP access** → Allow toggling MCP servers in `Extras` as normal, but restrict offered and executable MCP tools to `readOnlyHint: true`.
- **Unattended background jobs without an explicit allowlist** → Exclude MCP tools from non-interactive turns unless explicitly allowlisted.
- **Surfaces with per-session MCP overrides** → Code sessions only (via `ExtrasMenu`); Chat and Shell follow `Settings → MCP servers` directly.
- **Process lifecycle control** → The master `Enabled` toggle in `Settings → MCP servers` remains the sole lifecycle control; surface checkboxes govern exposure only so toggling a server on in Code `Extras` is instant and direct Home/PR integrations always work.
