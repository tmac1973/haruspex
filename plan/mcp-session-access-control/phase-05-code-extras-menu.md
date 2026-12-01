# Phase 05 — Code Session Extras Menu UI

**Depends on:** Phase 01, Phase 02, Phase 03, Phase 04 · **Enables:** nothing

## Goal

Add an **MCP servers** section to the Code session header's `ExtrasMenu.svelte` listing every master-enabled MCP server with per-session checkboxes, subtle status and read-only hints, a combined `Extras: N ▾` count covering Helpers and enabled MCP servers, and a unified `Use defaults` reset button — and update Code-tab refusal hints and Settings cross-reference copy to point to the `Extras` menu.

## Files touched

- `src/lib/components/code/ExtrasMenu.svelte` — render the **MCP servers** section alongside **Helpers**, list all `startableMcpServers()`, show subtle status hints (`stopped`, `starting…`, `failed`, `read-only only`), count Helpers + active MCP servers in `Extras: {count} ▾`, show the menu whenever either list is non-empty, persist toggles via `session.setSessionMcpServers`, and reset both `helpers` and `mcpServers` in `Use defaults`.
- `src/lib/components/code/ExtrasMenu.test.ts` — add component tests covering MCP server listing, default inheritance (`session.mcpServers === null`), opting in a server with `access.code: false`, opting out a server with `access.code: true`, hiding master-disabled servers, status/read-only hints, disabled state while `session.busy`, combined `Extras: N` count, visibility when no helpers exist but MCP servers do, and unified `Use defaults` reset.
- `src/lib/components/code/CodeSessionHeader.svelte` — update the top doc comment noting `ExtrasMenu` manages both Helpers and MCP servers (keeping `{#if session.capabilities.helpers}` as the local-session gate so `RemoteCodeSession` stays unchanged).
- `src/lib/components/settings/McpServerRow.svelte` — update the `Code` checkbox tooltip to `'Default for new Code sessions. Individual sessions can override this in their Extras menu.'` and render `<p class="hint">` on all server cards below the `Available in` checkboxes with `'Code sessions can override this in their Extras menu.'` (appending `' Home cards and PR badges still use GitHub while this server is enabled.'` in the same paragraph for GitHub catalog entries `github` and `github-hosted`).
- `src/lib/agent/tools/_mcpNames.ts` — update the Code-tab refusal message in `mcpAccessRefusal` to `` `${name} is not enabled for this Code session. The user can turn its server on in the Extras menu.` ``.
- `src/lib/agent/tools/load-tools.ts` — refine the interactive `id.startsWith('mcp:')` hint for Code-tab turns (`ctx.codeMode && !ctx.shellMode`) to `' The user can turn this server on in the session’s Extras menu (or Settings → MCP servers).'`.
- `src/lib/components/settings/McpServerRow.test.ts` — update card-hint assertions to verify every server card shows the Extras menu note and GitHub catalog entries append the Home cards / PR badges sentence.
- `src/lib/agent/tools/registry.mcpAccess.test.ts` — update Code-tab refusal-string assertion for the added Extras menu hint.
- `src/lib/agent/tools/load-tools.test.ts` — add test verifying an unavailable `mcp:<id>` family on an interactive Code-tab turn returns the Extras menu hint while Chat keeps the `Settings → MCP servers` hint.

## Steps

1. In `src/lib/components/code/ExtrasMenu.svelte`:
   - Import `startableMcpServers` from `#lib/stores/settings.ts`, `codeSessionMcpServers` from `#lib/agent/tools/_mcpNames.ts`, and `mcpState` from `#lib/stores/mcpServers.svelte.ts`.
   - Derive the reactive MCP lists (referencing `settings` so changes made in `Settings → MCP servers` reflect immediately):
     ```ts
     const mcpList = $derived.by(() => {
         void settings;
         return startableMcpServers().sort((a, b) => a.label.localeCompare(b.label));
     });
     const mcpOn = $derived.by(() => {
         void settings;
         return new Set(codeSessionMcpServers(session.mcpServers ?? null).map((s) => s.id));
     });
     ```
   - Update button visibility, count, and custom state:
     - Render when `{#if helperList.length > 0 || mcpList.length > 0}`.
     - `const count = $derived(helpersOn.size + mcpOn.size);`
     - `const custom = $derived((session.helpers ?? null) !== null || (session.mcpServers ?? null) !== null);`
     - Update button `title` to `'Helpers and MCP servers the agent can use. Applies from the next message.'`.
   - Add a helper function `mcpHint(id: string): string | null`:
     - Read `const status = mcpState(id).status.type;`
     - Build subtle hints: `'starting…'` when `'Starting'`, `'failed'` when `'Error'`, `'stopped'` when `'Stopped'` (or any non-`'Ready'` state); if `session.readOnly`, include `'read-only only'` (joining with `' · '` if both apply). Return `null` when `'Ready'` and not read-only.
   - Add `storeMcp(ids: string[] | null)` and `toggleMcp(id: string, on: boolean)`:
     ```ts
     async function storeMcp(ids: string[] | null) {
         try {
             await session.setSessionMcpServers?.(ids);
         } catch (e) {
             showToast(`Couldn't change MCP servers: ${errMessage(e)}`, { kind: 'error' });
         }
     }

     function toggleMcp(id: string, on: boolean) {
         const next = mcpList
             .filter((s) => (s.id === id ? on : mcpOn.has(s.id)))
             .map((s) => s.id);
         void storeMcp(next);
     }
     ```
   - Update `useDefaults()` (guarding optional `CodeSessionView` fields consistently with `?? null`):
     ```ts
     async function useDefaults() {
         if ((session.helpers ?? null) !== null) await store(null);
         if ((session.mcpServers ?? null) !== null) await storeMcp(null);
     }
     ```
     Update `Use defaults` button `title` to `'Follow the defaults in Settings → Code → Helpers and Settings → MCP servers.'`.
   - In the popover markup, keeping the existing `{#if helperList.length > 0}` guard around the Helpers section (and `{#if has3d}` around the 3D delegate block), render after the `3D delegate` block and before `Use defaults`:
     ```svelte
     {#if mcpList.length > 0}
         <div class="heading" title="Master-enabled servers from Settings → MCP servers.">
             MCP servers
         </div>
         {#each mcpList as s (s.id)}
             {@const hint = mcpHint(s.id)}
             <label
                 class="item"
                 title={session.readOnly
                     ? 'This session is read-only: only read-only tools from this server are offered.'
                     : 'Applies from the next message.'}
             >
                 <input
                     type="checkbox"
                     checked={mcpOn.has(s.id)}
                     disabled={session.busy}
                     onchange={(ev) => toggleMcp(s.id, ev.currentTarget.checked)}
                 />
                 <span class="label">{s.label}</span>
                 {#if hint}
                     <span class="hint">{hint}</span>
                 {/if}
             </label>
         {/each}
     {/if}
     ```
   - Add compact CSS for `.label` (flex/ellipsis) and `.hint` (muted smaller text, `margin-left: auto`, `white-space: nowrap`) matching the existing popover styling.
2. Update the header comment in `src/lib/components/code/CodeSessionHeader.svelte` to note that `ExtrasMenu` controls both Helpers and MCP servers.
3. In `src/lib/components/settings/McpServerRow.svelte`:
   - Change the `Code` checkbox `title` to `'Default for new Code sessions. Individual sessions can override this in their Extras menu.'`.
   - Replace the GitHub-only `<p class="hint">` below the `Available in` checkboxes with an unconditional `<p class="hint">` rendered on every server card:
     - Base text: `'Code sessions can override this in their Extras menu.'`
     - For GitHub catalog entries (`entry?.id === 'github' || entry?.id === 'github-hosted'`), append `' Home cards and PR badges still use GitHub while this server is enabled.'` in the same `<p class="hint">` paragraph.
4. In `src/lib/agent/tools/_mcpNames.ts`, update the Code-tab refusal message in `mcpAccessRefusal` to `` `${name} is not enabled for this Code session. The user can turn its server on in the Extras menu.` ``.
5. In `src/lib/agent/tools/load-tools.ts`, within the interactive `id.startsWith('mcp:')` hint branch, return `' The user can turn this server on in the session’s Extras menu (or Settings → MCP servers).'` when `ctx.codeMode && !ctx.shellMode`, keeping `' The user can enable it in Settings → MCP servers.'` for Chat.
6. Expand `src/lib/components/code/ExtrasMenu.test.ts` and update `src/lib/components/settings/McpServerRow.test.ts`, `src/lib/agent/tools/registry.mcpAccess.test.ts`, and `src/lib/agent/tools/load-tools.test.ts` to cover every scenario in the Test plan below.

## Build gate

```bash
make check
```

## Test plan

- **Component & unit tests (`npx vitest run src/lib/components/code/ExtrasMenu.test.ts src/lib/components/settings/McpServerRow.test.ts src/lib/agent/tools/registry.mcpAccess.test.ts src/lib/agent/tools/load-tools.test.ts`):**
  - `ExtrasMenu.test.ts`:
    - Lists all master-enabled (`enabled && setupComplete`) MCP servers sorted by label, including servers with `access.code: false`, and omits master-disabled or incomplete servers.
    - When `session.mcpServers` is `null`, checkboxes reflect each server's `access.code` default and `Use defaults` is disabled (when `helpers` is also `null`).
    - Checking an off-by-default server (e.g., Blender with `access.code: false`) calls `setSessionMcpServers` with the full explicit array of checked server IDs.
    - Unchecking an on-by-default server calls `setSessionMcpServers` without that ID (and `[]` when unchecking the last one).
    - `Extras: N ▾` counts enabled Helpers + enabled MCP servers combined.
    - Renders `ExtrasMenu` even if no helpers are registered as long as at least one master-enabled MCP server exists.
    - Shows subtle status hints (`stopped`, `starting…`, `failed`) when `mcpState(id).status.type !== 'Ready'` without disabling the checkbox, and shows `read-only only` when `session.readOnly` is true.
    - Disables MCP checkboxes and `Use defaults` while `session.busy` is true.
    - Clicking `Use defaults` resets both `session.helpers` and `session.mcpServers` to `null` when customized (and skips fields that are `null` or `undefined`).
    - Displays an error toast if `setSessionMcpServers` rejects.
  - `McpServerRow.test.ts`: confirms every server card shows `'Code sessions can override this in their Extras menu.'` and GitHub entries also include the Home cards / PR badges sentence in the same hint.
  - `registry.mcpAccess.test.ts` & `load-tools.test.ts`: confirm Code-tab refusal and `load_tools` hints mention the `Extras` menu, while Chat retains the `Settings → MCP servers` hint.
- **Manual end-to-end check (`make dev`):**
  - In `Settings → MCP servers`, configure two MCP servers (e.g., GitHub with `Code: on` and Blender with `Code: off`).
  - Open a new Code session: confirm `Extras` shows GitHub checked and Blender unchecked.
  - Check Blender in `Extras`, send a message, verify Blender tools are available on that turn.
  - Uncheck GitHub in `Extras`, restart the app, reopen the session, and verify the selection persisted and GitHub is no longer offered.
  - Fork the session (both read-only and worktree) and verify the fork inherits the MCP selection, with the read-only fork showing `read-only only` hints and restricting execution to `readOnlyHint: true` tools.

## Commit

```
feat(code): add per-session MCP server toggles to ExtrasMenu
```

## Rollback

Revert the commit. Code sessions continue working with `Settings → MCP servers` Code defaults (and any previously saved `mcp_servers` values remain harmless or can be left untouched).
