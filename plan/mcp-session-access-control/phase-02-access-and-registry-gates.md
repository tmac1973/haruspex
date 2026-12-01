# Phase 02 — MCP Access Resolution & Registry Enforcement

**Depends on:** Phase 01 · **Enables:** Phases 03, 04, 05

## Goal

Implement surface- and session-scoped MCP access resolution and enforce it identically in both tool schema offering (`getToolSchemas` / `resolveTurnTools`) and execution (`runTool`), covering Chat, Code sessions (including read-only restrictions), Shell Full Access vs. Read-only, delegated subtasks (preserving helper-backed delegates like `delegate_3d`), and non-interactive background jobs.

## Files touched

- `src/lib/agent/tools/types.ts` — add `readOnly?: boolean` to `ToolRegistration`; add `codeMcpServers?: string[] | null` and `toolAllowlist?: ReadonlySet<string>` to `ToolContext`.
- `src/lib/agent/tools/mcp.ts` — set `readOnly: descriptor.annotations?.readOnlyHint === true` inside `registerMcpTools`.
- `src/lib/agent/tools/_mcpNames.ts` — add `McpSurface`, `mcpServerAllowedOnSurface`, `codeSessionMcpServers`, `allowedMcpServerIds`, `isMcpToolAllowed`, and `mcpAccessRefusal` (kept here rather than `mcp.ts` to preserve the cycle-free import graph with `registry.ts`).
- `src/lib/agent/tools/registry.ts` — add `codeMcpServers?: string[] | null` to `ToolSchemaOpts`; add `mcpServers: Set<string>` to `ToolFilterOpts`; exclude `reg.category === 'mcp'` in `subtaskExcludes`; enforce master-enabled check for MCP tools in the `toolAllowlist` branch of `offeredSchemas`; enforce surface/session/read-only/interactive MCP rules in `shouldIncludeChatTool`, `shouldIncludeCodeTool`, and `runTool`.
- `src/lib/agent/loop.ts` — add `codeMcpServers?: string[] | null` to `AgentLoopOptions`.
- `src/lib/agent/loop/turnTools.ts` — include `'codeMcpServers'` in `TurnToolsInput` and forward `codeMcpServers: options.codeMcpServers` into `getToolSchemas`.
- `src/lib/agent/loop/context.ts` — capture `codeMcpServers: options.codeMcpServers ?? null` and `toolAllowlist: options.toolAllowlist ? new Set(options.toolAllowlist) : undefined` on the loop context.
- `src/lib/agent/loop/toolCalls.ts` — forward `codeMcpServers` and `toolAllowlist` into `executeTool`'s `ToolContext`.
- `src/lib/agent/tools/mcp.test.ts` — update interactive Chat/Code `getToolSchemas` test calls to pass `interactive: true`, and add tests for `_mcpNames.ts` resolution (`codeSessionMcpServers`, `mcpServerAllowedOnSurface`, `allowedMcpServerIds`) and `registerMcpTools` setting `readOnly`.
- `src/lib/agent/systemPrompt.test.ts` — update interactive Chat `getToolSchemas` test calls to pass `interactive: true` and add a test confirming `CONNECTED INTEGRATIONS` omits servers with `access.chat: false`.
- `src/lib/agent/tools/registry.mcpAccess.test.ts` — new dedicated test module (keeping `registry.test.ts` clean) with matrix tests for both `getToolSchemas()` and `executeTool()` across every surface, read-only Code sessions, subtasks (`delegate` and profiled `delegate_3d`), non-interactive jobs, allowlists, and master-disabled servers.

## Steps

1. In `src/lib/agent/tools/types.ts`:
   - Add `readOnly?: boolean;` to `ToolRegistration` (documented as true for tools annotated `readOnlyHint: true`, used to filter MCP tools in read-only Code sessions).
   - Add `codeMcpServers?: string[] | null;` and `toolAllowlist?: ReadonlySet<string>;` to `ToolContext`.
2. In `src/lib/agent/tools/mcp.ts`, update `registerMcpTools` to pass `readOnly: descriptor.annotations?.readOnlyHint === true` in the `registerTool({ ... })` call.
3. In `src/lib/agent/tools/_mcpNames.ts`, add the pure resolution and refusal helpers (importing `DEFAULT_MCP_ACCESS` and `startableMcpServers` from `#lib/stores/settings.ts` and `type McpServerConfig` from `#lib/ipc/gen/McpServerConfig.ts`):
   - `export type McpSurface = 'chat' | 'code' | 'shell';`
   - `export function mcpServerAllowedOnSurface(server: McpServerConfig, surface: McpSurface): boolean`: returns `server.access?.[surface] ?? DEFAULT_MCP_ACCESS[surface]`.
   - `export function codeSessionMcpServers(stored: string[] | null | undefined): McpServerConfig[]`:
     - Reads `const startable = startableMcpServers();` (enforces the master invariant: disabled or incomplete servers are never included).
     - When `stored === null || stored === undefined`, returns `startable.filter((s) => mcpServerAllowedOnSurface(s, 'code'))`.
     - Otherwise, builds `const allow = new Set(stored)` and returns `startable.filter((s) => allow.has(s.id))`.
   - `export interface McpTurnScope { interactive: boolean; codeMode: boolean; shellMode: boolean; subtask: boolean; codeMcpServers?: string[] | null; }`
   - `export function allowedMcpServerIds(scope: McpTurnScope): Set<string>`:
     - If `!scope.interactive || scope.subtask`: return `new Set()`.
     - If `scope.codeMode && !scope.shellMode` (Code tab): return `new Set(codeSessionMcpServers(scope.codeMcpServers).map((s) => s.id))`.
     - If `scope.codeMode && scope.shellMode` (Shell Full Access): return `new Set(startableMcpServers().filter((s) => mcpServerAllowedOnSurface(s, 'shell')).map((s) => s.id))`.
     - If `!scope.codeMode && scope.shellMode` (Shell Read-only): return `new Set()`.
     - Otherwise (interactive Chat): return `new Set(startableMcpServers().filter((s) => mcpServerAllowedOnSurface(s, 'chat')).map((s) => s.id))`.
   - `export function isMcpToolAllowed(name: string, allowedIds: ReadonlySet<string>): boolean`:
     - Parses `name` via `parseMcpToolName(name)` — returns `false` if null, `!allowedIds.has(parsed.serverId)`, or `!isMcpToolEnabled(name)`.
   - `export function mcpAccessRefusal(name: string, readOnlyTool: boolean, ctx: { interactive?: boolean; codeMode: boolean; shellMode: boolean; codeReadOnly?: boolean; subtask?: boolean; codeMcpServers?: string[] | null; toolAllowlist?: ReadonlySet<string> }): string | null`:
     - First check `!isMcpToolEnabled(name)` → return `` `${name} is switched off. The user can enable it in Settings → MCP servers.` ``.
     - If `ctx.subtask` → return `'MCP tools are not available to delegated subtasks.'`.
     - If `ctx.toolAllowlist?.has(name)` → return `null` (explicit job allowlist passes once master-enabled check succeeded).
     - If `!ctx.interactive` → return `'MCP tools are only available in an interactive session with the user.'`.
     - If `ctx.shellMode && !ctx.codeMode` → return `'MCP tools are not available in Read-only Shell mode.'`.
     - Compute `const allowed = allowedMcpServerIds({ interactive: true, codeMode: ctx.codeMode, shellMode: ctx.shellMode, subtask: false, codeMcpServers: ctx.codeMcpServers })`.
     - If `!isMcpToolAllowed(name, allowed)`:
       - In Code tab (`ctx.codeMode && !ctx.shellMode`): return `` `${name} is not enabled for this Code session.` ``.
       - In Shell Full Access (`ctx.codeMode && ctx.shellMode`): return `` `${name} is not enabled for Shell.` ``.
       - In Chat: return `` `${name} is not enabled for Chat.` ``.
     - If `ctx.codeMode && !ctx.shellMode && ctx.codeReadOnly && !readOnlyTool` → return `'This session is read-only; only read-only MCP tools can run here.'`.
     - Return `null`.
4. In `src/lib/agent/tools/registry.ts`:
   - Import `allowedMcpServerIds`, `isMcpToolAllowed`, and `mcpAccessRefusal` from `#lib/agent/tools/_mcpNames.ts`.
   - Add `codeMcpServers?: string[] | null` to `ToolSchemaOpts` and `mcpServers: Set<string>` to `ToolFilterOpts`.
   - In `subtaskExcludes`: add `reg.category === 'mcp'` to the exclusion list (helpers remain gated by `subtaskHelpers`, so `delegate_3d` and any future helper-backed profiled subtask keep their helper tools).
   - In `offeredSchemas()`'s existing `if (opts.toolAllowlist)` short-circuit branch (which runs before mode/surface filtering and is how non-interactive jobs with an explicit `toolAllowlist` receive named tools):
     - Keep the existing `if (opts.subtask && subtaskExcludes(reg, subtaskHelpers)) continue;` check (so subtasks never receive MCP tools even via an allowlist).
     - Add `if (reg.category === 'mcp' && !isMcpToolEnabled(name)) continue;` before pushing `reg.schema`, so an explicit `toolAllowlist` can expose a master-enabled MCP tool on a non-interactive turn while still enforcing the master switch and per-tool toggles.
   - In `offeredSchemas()`'s non-allowlist branch: compute `mcpServers: allowedMcpServerIds({ interactive, codeMode: opts.codeMode ?? false, shellMode: opts.shellMode ?? false, subtask: opts.subtask ?? false, codeMcpServers: opts.codeMcpServers })` inside `filter`.
   - In `shouldIncludeCodeTool`: replace `if (reg.category === 'mcp') return isMcpToolEnabled(name);` with:
     ```ts
     if (reg.category === 'mcp') {
         if (opts.codeReadOnly && reg.readOnly !== true) return false;
         return isMcpToolAllowed(name, opts.mcpServers);
     }
     ```
   - In `shouldIncludeChatTool`: replace `if (reg.category === 'mcp' && !isMcpToolEnabled(name)) return false;` with:
     ```ts
     if (reg.category === 'mcp' && !isMcpToolAllowed(name, opts.mcpServers)) return false;
     ```
   - In `runTool`: replace the `if (reg.category === 'mcp' && !isMcpToolEnabled(name))` block with:
     ```ts
     if (reg.category === 'mcp') {
         const refusal = mcpAccessRefusal(name, reg.readOnly === true, ctx);
         if (refusal) return toolResult(toolError(refusal));
     }
     ```
   - `shouldIncludeShellTool` continues returning `false` for `category === 'mcp'`. All interactive callers (`src/lib/stores/chat.svelte.ts`, `src/lib/code/runCodeTurn.ts`, `src/lib/shell/runShellTurn.ts`) already pass `interactive: true`, and `src/lib/agent/runEphemeralTurn.ts` forwards `options.interactive`, so no caller changes are needed here.
5. Thread `codeMcpServers` and `toolAllowlist` through the agent loop:
   - `src/lib/agent/loop.ts`: add `codeMcpServers?: string[] | null` to `AgentLoopOptions`.
   - `src/lib/agent/loop/turnTools.ts`: add `'codeMcpServers'` to `TurnToolsInput` and forward it to `getToolSchemas`.
   - `src/lib/agent/loop/context.ts`: store `codeMcpServers: options.codeMcpServers ?? null` and `toolAllowlist: options.toolAllowlist ? new Set(options.toolAllowlist) : undefined` on the loop context.
   - `src/lib/agent/loop/toolCalls.ts`: pass `codeMcpServers: ctx.codeMcpServers` and `toolAllowlist: ctx.toolAllowlist` in the `executeTool(...)` context object.
6. Update existing interactive Chat/Code `getToolSchemas` calls in `src/lib/agent/tools/mcp.test.ts` and `src/lib/agent/systemPrompt.test.ts` to pass `interactive: true`, and write the full access-matrix tests in `src/lib/agent/tools/mcp.test.ts` and `src/lib/agent/tools/registry.mcpAccess.test.ts`.

## Build gate

```bash
make check
```

## Test plan

- **Unit tests (`npx vitest run src/lib/agent/tools/mcp.test.ts src/lib/agent/tools/registry.mcpAccess.test.ts src/lib/agent/systemPrompt.test.ts`):**
  - **Chat (`interactive: true`):** offers and executes MCP tools only from master-enabled servers with `access.chat: true`; refuses `access.chat: false` in both `getToolSchemas` and `executeTool`. Lean mode continues excluding MCP.
  - **Shell Read-only (`shellMode: true, codeMode: false, interactive: true`):** offers zero MCP tools even when `access.shell: true`; `executeTool` refuses.
  - **Shell Full Access (`shellMode: true, codeMode: true, interactive: true`):** offers zero MCP tools by default (`access.shell: false`); offers and executes MCP tools when `access.shell: true`; `executeTool` refuses when `access.shell: false`.
  - **Code tab (`codeMode: true, shellMode: false, interactive: true`):**
    - `codeMcpServers: null` follows `access.code`.
    - `codeMcpServers: ['srv-b']` offers only `srv-b` (even when `srv-b` has `access.code: false`) and excludes `srv-a` (even when `srv-a` has `access.code: true`).
    - Master-disabled server listed in `codeMcpServers` is never offered and refused by `executeTool`.
    - Mid-session toggle off: `executeTool` refuses a call to a server omitted from `codeMcpServers`.
  - **Read-only Code session (`codeReadOnly: true`):** offers and executes only MCP tools registered with `readOnlyHint: true`; omits and refuses non-read-only MCP tools (including tools with no annotations).
  - **Code subtasks (`subtask: true`):** receives zero MCP tools (with or without `toolAllowlist`) and `executeTool` refuses MCP calls; profiled `delegate_3d` (`subtask: true, subtaskHelpers: ['3d'], toolAllowlist: ['check_3d', ...]`) still receives and executes `check_3d`.
  - **Non-interactive background jobs (`interactive: false`):** without `toolAllowlist`, receives zero MCP tools and `executeTool` refuses; with explicit `toolAllowlist` naming a master-enabled MCP tool, offers and executes it; with explicit `toolAllowlist` naming a master-disabled MCP tool, neither offers nor executes it.
  - **System prompt & deferred families:** `resolveTurnTools` omits disabled servers from `deferredTools` (`mcp:<id>`), and `buildSystemPrompt` omits disabled servers from `CONNECTED INTEGRATIONS`.

## Commit

```
feat(mcp): enforce per-surface and per-session MCP access gates in tool registry
```

## Rollback

Revert the commit. Phase 01's data fields remain dormant in place and the registry reverts cleanly to global `isMcpToolEnabled` gating.
