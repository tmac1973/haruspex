/**
 * MCP tool naming and per-tool enablement.
 *
 * Split out of `mcp.ts` to break a cycle: `mcp.ts` registers *through*
 * `registry.ts`, so `registry.ts` cannot import it back — the same reason
 * `registry.ts` imports `memoryActive()` rather than the memory tool module.
 * Both sides import this instead, and it imports only settings.
 */

import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import { DEFAULT_MCP_ACCESS, startableMcpServers } from '#lib/stores/settings.ts';

/** Separator between the prefix, the server id and the tool name. */
const NAME_SEP = '__';
const NAME_PREFIX = 'mcp';

/**
 * `mcp__<serverId>__<toolName>`.
 *
 * Two servers exposing `search` must not collide, and the prefix makes it
 * obvious in the UI and in logs where a tool came from.
 */
export function mcpToolName(serverId: string, toolName: string): string {
	return `${NAME_PREFIX}${NAME_SEP}${serverId}${NAME_SEP}${toolName}`;
}

/**
 * Split a registered name back into its parts.
 *
 * Bounded rather than a plain split: a server may legitimately name a tool
 * `read__file`, and splitting on every separator would mangle it. Two splits,
 * then everything remaining is the tool's own name.
 */
export function parseMcpToolName(name: string): { serverId: string; toolName: string } | null {
	if (!name.startsWith(`${NAME_PREFIX}${NAME_SEP}`)) return null;
	const rest = name.slice(NAME_PREFIX.length + NAME_SEP.length);
	const sep = rest.indexOf(NAME_SEP);
	if (sep <= 0) return null;
	const serverId = rest.slice(0, sep);
	const toolName = rest.slice(sep + NAME_SEP.length);
	return toolName ? { serverId, toolName } : null;
}

/**
 * The catalog's tested default tool list, per running server.
 *
 * Held here rather than read from the catalog on demand because resolution
 * happens inside `getToolSchemas`, which is synchronous and on the hot path of
 * every request; the catalog lives behind an async command. The server manager
 * records it when it starts a server.
 */
const defaults = new Map<string, string[]>();

export function setMcpDefaultTools(serverId: string, toolNames: string[]): void {
	defaults.set(serverId, [...toolNames]);
}

export function clearMcpDefaultTools(serverId: string): void {
	defaults.delete(serverId);
}

export function mcpDefaultTools(serverId: string): string[] {
	return defaults.get(serverId) ?? [];
}

/**
 * Whether an MCP tool is switched on for its server.
 *
 * Resolution order, and the reason for it: an explicit per-tool decision by the
 * user always wins; absent one, the catalog entry's tested `defaultTools` is
 * what shipped enabled. A tool the user has never seen and the catalog never
 * vouched for stays **off** — enabling everything by default is exactly how a
 * 30-tool server wrecks tool selection on the small tiers.
 *
 * A server that is not startable has no enabled tools at all, so disabling a
 * server withdraws its tools without needing a second mechanism.
 */
export function isMcpToolEnabled(name: string): boolean {
	const parsed = parseMcpToolName(name);
	if (!parsed) return false;
	const server = startableMcpServers().find((s) => s.id === parsed.serverId);
	if (!server) return false;
	const explicit = server.toolEnabled[parsed.toolName];
	if (typeof explicit === 'boolean') return explicit;
	return mcpDefaultTools(parsed.serverId).includes(parsed.toolName);
}

/** Agent surfaces that can expose MCP server tools. */
export type McpSurface = 'chat' | 'code' | 'shell';

/** Whether `server` is enabled by default on `surface` (filling missing fields from defaults). */
export function mcpServerAllowedOnSurface(server: McpServerConfig, surface: McpSurface): boolean {
	return server.access?.[surface] ?? DEFAULT_MCP_ACCESS[surface];
}

/**
 * The master-enabled MCP servers a Code session offers: its explicit allowlist
 * when customized, or the servers with `access.code` enabled when `null`/absent.
 * A server disabled or incomplete in Settings → MCP servers is never returned.
 */
export function codeSessionMcpServers(stored: string[] | null | undefined): McpServerConfig[] {
	const startable = startableMcpServers();
	if (stored === null || stored === undefined) {
		return startable.filter((s) => mcpServerAllowedOnSurface(s, 'code'));
	}
	const allow = new Set(stored);
	return startable.filter((s) => allow.has(s.id));
}

export interface McpTurnScope {
	interactive: boolean;
	codeMode: boolean;
	shellMode: boolean;
	subtask: boolean;
	codeMcpServers?: string[] | null;
}

/**
 * The master-enabled MCP server ids allowed on a non-allowlisted turn.
 * Non-interactive runs, subtasks and Read-only Shell receive none.
 */
export function allowedMcpServerIds(scope: McpTurnScope): Set<string> {
	if (!scope.interactive || scope.subtask) return new Set();
	if (scope.codeMode && !scope.shellMode) {
		return new Set(codeSessionMcpServers(scope.codeMcpServers).map((s) => s.id));
	}
	if (scope.codeMode && scope.shellMode) {
		return new Set(
			startableMcpServers()
				.filter((s) => mcpServerAllowedOnSurface(s, 'shell'))
				.map((s) => s.id)
		);
	}
	if (scope.shellMode) return new Set();
	return new Set(
		startableMcpServers()
			.filter((s) => mcpServerAllowedOnSurface(s, 'chat'))
			.map((s) => s.id)
	);
}

/** Whether MCP tool `name` is both master/per-tool enabled and on an allowed server for this turn. */
export function isMcpToolAllowed(name: string, allowedIds: ReadonlySet<string>): boolean {
	const parsed = parseMcpToolName(name);
	if (!parsed || !allowedIds.has(parsed.serverId)) return false;
	return isMcpToolEnabled(name);
}

export interface McpExecContext {
	interactive?: boolean;
	codeMode: boolean;
	shellMode: boolean;
	codeReadOnly?: boolean;
	subtask?: { depth: 1 };
	codeMcpServers?: string[] | null;
	toolAllowlist?: ReadonlySet<string>;
}

function surfaceRefusal(name: string, ctx: McpExecContext): string {
	if (ctx.codeMode && !ctx.shellMode) {
		return `${name} is not enabled for this Code session. The user can turn its server on in the Extras menu.`;
	}
	if (ctx.codeMode && ctx.shellMode) {
		return `${name} is not enabled for Shell. The user can enable Shell access for its server in Settings → MCP servers.`;
	}
	return `${name} is not enabled for Chat. The user can enable Chat access for its server in Settings → MCP servers.`;
}

/**
 * Execution-time hard gate for MCP tools (`registry.ts` `runTool`).
 * Mirrors `offeredSchemas` so a server toggled off mid-session (or excluded by
 * surface, read-only mode, subtask, or non-interactive run) cannot execute via
 * history-cached or hallucinated tool names. Returns null when allowed.
 */
export function mcpAccessRefusal(
	name: string,
	readOnlyTool: boolean,
	ctx: McpExecContext
): string | null {
	if (!isMcpToolEnabled(name)) {
		return `${name} is switched off. The user can enable it in Settings → MCP servers.`;
	}
	if (ctx.subtask) return 'MCP tools are not available to delegated subtasks.';
	if (ctx.toolAllowlist?.has(name)) return null;
	if (!ctx.interactive) {
		return 'MCP tools are only available in an interactive session with the user.';
	}
	if (ctx.shellMode && !ctx.codeMode) {
		return 'MCP tools are not available in Read-only Shell mode.';
	}
	const allowed = allowedMcpServerIds({
		interactive: true,
		codeMode: ctx.codeMode,
		shellMode: ctx.shellMode,
		subtask: false,
		codeMcpServers: ctx.codeMcpServers
	});
	if (!isMcpToolAllowed(name, allowed)) return surfaceRefusal(name, ctx);
	const readOnlyCode = ctx.codeMode && !ctx.shellMode && ctx.codeReadOnly;
	if (readOnlyCode && !readOnlyTool) {
		return 'This session is read-only; only read-only MCP tools can run here.';
	}
	return null;
}
