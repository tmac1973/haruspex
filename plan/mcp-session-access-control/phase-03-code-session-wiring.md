# Phase 03 — Code Session Store & Turn Wiring

**Depends on:** Phase 01, Phase 02 · **Enables:** Phase 05

## Goal

Wire per-session `mcpServers: string[] | null` through `CodeSession`, `CodeSessionView`, and `runCodeTurn` so every Code tab session loads, persists, forks, and passes its MCP server selection into `resolveTurnTools` and `runAgentLoop`.

## Files touched

- `src/lib/stores/code.svelte.ts` — add `mcpServers = $state<string[] | null>(null)` to `CodeSession`, hydrate it from `CodeSessionRecord.mcpServers` on load/fork, add `setSessionMcpServers(ids: string[] | null)` with optimistic update and rollback on DB error (mirroring `setSessionHelpers`), and pass `mcpServers` into `runCodeTurn`.
- `src/lib/code/sessionView.ts` — expose `readonly mcpServers?: S['mcpServers']` and `setSessionMcpServers?: S['setSessionMcpServers']` on `CodeSessionView`.
- `src/lib/code/runCodeTurn.ts` — add `mcpServers?: string[] | null` to `CodeTurnOptions` and forward `codeMcpServers: o.mcpServers ?? null` to `prepareSystem` (`resolveTurnTools`) and `runAgentLoop`.
- `src/lib/stores/code.test.ts` — add tests verifying `setSessionMcpServers` persists via `code_session_update_meta`, rolls back on failure, and preserves `mcpServers` when loading a forked session.
- `src/lib/code/runCodeTurn.test.ts` — add tests verifying `runCodeTurn` forwards `mcpServers` as `codeMcpServers` to both `resolveTurnTools` and `runAgentLoop`.

## Steps

1. In `src/lib/code/runCodeTurn.ts`:
   - Add `mcpServers?: string[] | null;` to `CodeTurnOptions` (comment: `/** The MCP server ids the session offers; null: the servers with Code enabled in Settings → MCP servers. */`).
   - In `runCodeTurn()`, pass `codeMcpServers: o.mcpServers ?? null` in the `prepareSystem` options object (line ~251 alongside `codeHelpers`) and in the `runAgentLoop` options object (line ~299 alongside `codeHelpers`).
2. In `src/lib/stores/code.svelte.ts`:
   - Add `mcpServers = $state<string[] | null>(null);` on `CodeSession` alongside `helpers = $state<string[] | null>(null);`.
   - Hydrate `this.mcpServers = record.mcpServers;` wherever `this.helpers = record.helpers;` is hydrated (constructor / load / fork).
   - Add `setSessionMcpServers` right after `setSessionHelpers`:
     ```ts
     /** Null puts the session back on the Code defaults in Settings → MCP servers. Applies from the next turn. */
     setSessionMcpServers = async (ids: string[] | null): Promise<void> => {
         const prev = this.mcpServers;
         this.mcpServers = ids;
         try {
             await updateCodeSessionMeta(this.id, { mcpServers: ids });
         } catch (e) {
             this.mcpServers = prev;
             throw e;
         }
     };
     ```
   - In the `runCodeTurn` invocation (next to `helpers: this.helpers ? [...this.helpers] : null`), pass:
     ```ts
     mcpServers: this.mcpServers ? [...this.mcpServers] : null,
     ```
3. In `src/lib/code/sessionView.ts`:
   - Add `readonly mcpServers?: S['mcpServers'];` and `setSessionMcpServers?: S['setSessionMcpServers'];` alongside `helpers` / `setSessionHelpers` on `CodeSessionView`.
   - Confirm `RemoteCodeSession` (`src/lib/peers/remoteCodeSession.svelte.ts`) needs no changes because these properties are optional on `CodeSessionView` and `capabilities.helpers` remains `false`.
4. Add unit tests verifying:
   - `CodeSession.setSessionMcpServers(['mcp-1'])` updates reactive state, calls `updateCodeSessionMeta(id, { mcpServers: ['mcp-1'] })`, and rolls back `this.mcpServers` if the IPC call rejects.
   - `CodeSession.setSessionMcpServers(null)` resets to `null` and sends `{ mcpServers: null }`.
   - `runCodeTurn` forwards `mcpServers` as `codeMcpServers` to both `resolveTurnTools` (system prompt / deferred tool index) and `runAgentLoop` (execution-time `ToolContext`).

## Build gate

```bash
make check
```

## Test plan

- **Unit tests (`npx vitest run src/lib/code/runCodeTurn.test.ts src/lib/stores/code.test.ts`):**
  - Hydrating a session from a `CodeSessionRecord` with `mcpServers: ['mcp-godot']` populates `session.mcpServers` and sends `codeMcpServers: ['mcp-godot']` on the next turn.
  - Calling `setSessionMcpServers` updates state optimistically, invokes `code_session_update_meta` with JSON-encoded array (or `null`), and rolls back on IPC error.
  - A turn with `mcpServers: ['mcp-godot']` passes `codeMcpServers: ['mcp-godot']` to `resolveTurnTools` and `runAgentLoop` so only that server's tools appear in `tools` / `deferredTools` and pass `runTool`.
  - Forking a session whose DB row holds `mcp_servers` loads the forked `CodeSession` with the same `mcpServers`.

## Commit

```
feat(code): wire per-session mcpServers through CodeSession and runCodeTurn
```

## Rollback

Revert the commit. Code sessions revert to passing `codeMcpServers: undefined` (which falls back to `Settings → MCP servers` Code defaults via Phase 02).
