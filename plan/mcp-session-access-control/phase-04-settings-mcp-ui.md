# Phase 04 — Settings → MCP Server Card & Tool Budget UI

**Depends on:** Phase 01, Phase 02 · **Enables:** Phase 05

## Goal

Expose per-server `Chat`, `Code`, and `Shell (Full access)` access checkboxes directly on each server card in `Settings → MCP servers`, clarify that Home cards and PR badges continue using GitHub directly while enabled, update Chat/Shell MCP refusal and `load_tools` messages to point to `Settings → MCP servers`, and update `McpToolList.svelte` so its tool-budget warning reflects the worst-case surface enabled for that server.

## Files touched

- `src/lib/agent/mcpBudget.ts` — add pure helpers `serverBudgetSurfaces(server)` and `evaluateServerToolBudget({ candidates, modelId, modelLabel })` to determine which surfaces to evaluate for a server (including the all-off fallback) and select the worst-case surface with a surface-named warning.
- `src/lib/agent/mcpBudget.test.ts` — add unit tests for `serverBudgetSurfaces` (Chat-only, Code-only, Shell-only, multi-surface, all-off fallback) and `evaluateServerToolBudget` (worst-case selection, tie-breaking, empty-candidates fallback, within-budget null warning, surface-named warning).
- `src/lib/components/settings/McpServerRow.svelte` — add the always-visible **Available in** checkbox row (`Chat`, `Code`, `Shell (Full access)`) bound to `config.access`, add the GitHub Home cards / PR badges note for GitHub catalog entries (`github` / `github-hosted`), and pass `server={config}` to `<McpToolList>`.
- `src/lib/components/settings/McpToolList.svelte` — accept `server: McpServerConfig` prop, build candidate schemas from `serverBudgetSurfaces(server)` via `getToolSchemas`, and evaluate the warning with `evaluateServerToolBudget`.
- `src/lib/agent/tools/_mcpNames.ts` — enrich the Chat and Shell refusal messages in `mcpAccessRefusal` to direct the user to `Settings → MCP servers`.
- `src/lib/agent/tools/load-tools.ts` — add a refusal hint pointing to `Settings → MCP servers` when an `mcp:<id>` family is requested on an interactive, non-subtask, non-read-only-Shell turn and is not offered.
- `src/lib/agent/tools/registry.mcpAccess.test.ts` — update Chat and Shell refusal-string assertions to expect the `Settings → MCP servers` guidance.
- `src/lib/agent/tools/load-tools.test.ts` — add tests confirming unavailable `mcp:<id>` families return the `Settings → MCP servers` hint on interactive turns and omit it on non-interactive / subtask / read-only-Shell turns.
- `src/lib/components/settings/McpServerRow.test.ts` — add component tests for toggling `Chat`, `Code`, and `Shell (Full access)` checkboxes, verifying `onchange` receives updated `config.access`, verifying the GitHub Home/PR note shows for GitHub catalog entries and is omitted for non-GitHub servers, and verifying `<McpToolList>` evaluates budgets for Code-only and all-off servers.

## Steps

1. In `src/lib/agent/mcpBudget.ts`, add two pure exported helpers:
   - `export interface SurfaceBudgetQuery { surface: string; opts: { hasWorkingDir: boolean; interactive: true; codeMode?: boolean; shellMode?: boolean; codeMcpServers?: string[] }; }`
   - `export function serverBudgetSurfaces(server: Pick<McpServerConfig, 'id' | 'access'>): SurfaceBudgetQuery[]`:
     - If `server.access.chat`, push `{ surface: 'Chat', opts: { hasWorkingDir: false, interactive: true } }`.
     - If `server.access.code`, push `{ surface: 'Code', opts: { hasWorkingDir: true, interactive: true, codeMode: true } }`.
     - If `server.access.shell`, push `{ surface: 'Shell (Full access)', opts: { hasWorkingDir: true, interactive: true, codeMode: true, shellMode: true } }`.
     - If none of the three are true, return `[{ surface: 'Code', opts: { hasWorkingDir: true, interactive: true, codeMode: true, codeMcpServers: [server.id] } }]`.
   - `export interface SurfaceBudgetCandidate { surface: string; schemas: ToolDefinition[]; }`
   - `export interface SurfaceToolBudget extends ToolBudget { surface: string | null; }`
   - `export function evaluateServerToolBudget(args: { candidates: SurfaceBudgetCandidate[]; modelId: string | null | undefined; modelLabel?: string }): SurfaceToolBudget`:
     - If `candidates.length === 0`, return `{ ...evaluateToolBudget({ schemas: [], modelId: args.modelId, modelLabel: args.modelLabel }), surface: null }`.
     - Evaluate `evaluateToolBudget({ schemas: c.schemas, modelId: args.modelId, modelLabel: args.modelLabel })` for each candidate (which always resolves `modelLabel` to a non-empty string via `args.modelLabel ?? args.modelId ?? 'the active model'`), picking the candidate with the largest `toolCount` (breaking ties by larger `estimatedTokens`).
     - When `best.overBudget` is true, return `{ ...best, surface: bestSurface, warning: `${best.toolCount} tools enabled in ${bestSurface} (~${best.estimatedTokens.toLocaleString()} tokens per request). ${best.modelLabel} selects reliably up to about ${best.maxTools}.` }`; otherwise return `{ ...best, surface: null, warning: null }`.
2. In `src/lib/components/settings/McpServerRow.svelte`:
   - Add an always-visible `Available in` section on the server card positioned between the actions/addon area and the Proxy selector, so users can configure defaults immediately after adding a server:
     - Three inline checkboxes:
       - `Chat` (`checked={config.access.chat}`, title: `'Expose this server’s tools in interactive Chat turns (off in Lean mode).'`).
       - `Code` (`checked={config.access.code}`, title: `'Expose this server’s tools in Code sessions by default.'`).
       - `Shell (Full access)` (`checked={config.access.shell}`, title: `'Expose this server’s tools in Shell tabs switched to Full access. Read-only Shell never uses MCP tools.'`).
     - Toggling any checkbox calls `onchange({ ...config, access: { ...config.access, [key]: checked } })`.
     - When `entry?.id === 'github' || entry?.id === 'github-hosted'`, render `<p class="hint">` below the checkboxes with `'Home cards and PR badges still use GitHub while this server is enabled.'`.
   - Pass `server={config}` to `<McpToolList>` where `<McpToolList>` is rendered inside `McpServerRow.svelte`.
3. In `src/lib/components/settings/McpToolList.svelte`:
   - Add `server: McpServerConfig` to `Props` and reference `getLiveSettings()` inside `$derived.by(...)` so changes to `access` or `toolEnabled` recompute the budget immediately.
   - Compute `candidates = serverBudgetSurfaces(server).map(({ surface, opts }) => ({ surface, schemas: getToolSchemas(opts) }))` and pass them into `evaluateServerToolBudget({ candidates, modelId: activeModelId(), modelLabel: activeModelId() ?? undefined })`.
4. In `src/lib/agent/tools/_mcpNames.ts`, update the Chat and Shell refusal messages in `mcpAccessRefusal` to:
   - Shell Full Access: `` `${name} is not enabled for Shell. The user can enable Shell access for its server in Settings → MCP servers.` ``
   - Chat: `` `${name} is not enabled for Chat. The user can enable Chat access for its server in Settings → MCP servers.` ``
5. In `src/lib/agent/tools/load-tools.ts`, when `family` is not found and `id.startsWith('mcp:')`:
   - If `ctx.interactive && !ctx.subtask && !(ctx.shellMode && !ctx.codeMode)`, set `hint` to `' The user can enable it in Settings → MCP servers.'`; otherwise leave `hint` empty.
6. Add and update tests in `src/lib/agent/mcpBudget.test.ts`, `src/lib/components/settings/McpServerRow.test.ts`, `src/lib/agent/tools/registry.mcpAccess.test.ts`, and `src/lib/agent/tools/load-tools.test.ts`.

## Build gate

```bash
make check
```

## Test plan

- **Unit tests (`npx vitest run src/lib/agent/mcpBudget.test.ts src/lib/agent/tools/registry.mcpAccess.test.ts src/lib/agent/tools/load-tools.test.ts`):**
  - `serverBudgetSurfaces`: returns only Chat for Chat-only, only Code for Code-only, only Shell for Shell-only, all enabled surfaces for multi-surface, and the Code fallback query (`codeMcpServers: [server.id]`) when all three defaults are false.
  - `evaluateServerToolBudget`: returns `{ toolCount: 0, warning: null, surface: null }` for empty `candidates`; picks the surface with the largest tool count (breaking ties by tokens), names that surface and resolved `modelLabel` in `warning` when over budget, and returns `warning: null, surface: null` when all surfaces are within `maxTools`.
  - `registry.mcpAccess.test.ts`: Chat and Shell Full Access refusals include `Settings → MCP servers`.
  - `load-tools.test.ts`: requesting an unavailable `mcp:<id>` family returns the `Settings → MCP servers` hint on interactive Chat/Code turns and omits it on non-interactive, subtask, or read-only Shell turns.
- **Component tests (`npx vitest run src/lib/components/settings/McpServerRow.test.ts`):**
  - Renders `Chat`, `Code`, and `Shell (Full access)` checkboxes always visible on the card reflecting `config.access`.
  - Toggling each checkbox emits `onchange` with only that surface bit flipped and all other config fields intact.
  - Displays the Home cards / PR badges note for GitHub catalog entries (`github` and `github-hosted`) and omits it for non-GitHub servers (e.g., Playwright, Blender).
  - Opening `Tools` on a Code-only server (`chat: false, code: true, shell: false`) or an all-off server (`chat: false, code: false, shell: false`) evaluates the budget warning without crashing and reflects the server's tool count.
- **Manual check (`make dev`):**
  - Open `Settings → MCP servers`, uncheck `Chat` on a running server, verify Chat no longer lists it in `CONNECTED INTEGRATIONS` or `MORE TOOLS`, and verify Home GitHub cards still refresh when GitHub has all three surfaces unchecked.

## Commit

```
feat(settings): add per-server Chat/Code/Shell toggles and surface-aware budget warning in MCP settings
```

## Rollback

Revert the commit. Underlying `access` fields and Phase 02 registry enforcement remain intact and default to `Chat: on, Code: on, Shell: off`.
