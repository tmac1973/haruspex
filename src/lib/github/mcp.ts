/**
 * Low-level GitHub MCP server discovery and tool invocation helpers, shared
 * by `#lib/github/issues.ts`, `#lib/github/requests.ts`, and `#lib/home/github.ts`
 * without introducing a circular dependency between `github/` and `home/`.
 */
import { invoke } from '@tauri-apps/api/core';
import type { McpCallOutcome } from '#lib/ipc/gen/McpCallOutcome.ts';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import { getSettings } from '#lib/stores/settings.ts';
import { mcpState } from '#lib/stores/mcpServers.svelte.ts';

/** The catalog id of GitHub (sign in), the hosted server. */
export const GITHUB_HOSTED_ENTRY = 'github-hosted';

/**
 * The configured GitHub MCP server: either the local token-based catalog
 * server (`github`) or the hosted OAuth server (`github-hosted`), both of
 * which answer the same tools (#1452). An enabled one wins, so a token server
 * turned off doesn't hide a running sign-in; between two enabled, or two
 * disabled, the token one wins, as it always has. A disabled one is still
 * returned when it's all there is, so the card can say to turn it on.
 */
export function githubServer(): McpServerConfig | null {
	const servers = getSettings().integrations.mcp.servers;
	const token = servers.find((s) => s.source.kind === 'catalog' && s.source.entryId === 'github');
	const hosted = servers.find(
		(s) => s.source.kind === 'remote' && s.source.entryId === GITHUB_HOSTED_ENTRY
	);
	if (token?.enabled) return token;
	if (hosted?.enabled) return hosted;
	return token ?? hosted ?? null;
}

/**
 * `issue_read` `get`'s issue. The pinned github-mcp-server (v1.12.0) returns
 * its fields at the top level; the hosted server, a newer one, wraps them as
 * `{ issue, method }`. Both are read.
 */
export function issueOf<T>(reply: unknown): T {
	const wrapped = (reply as { issue?: unknown } | null)?.issue;
	return (wrapped && typeof wrapped === 'object' ? wrapped : reply) as T;
}

/**
 * `issue_read` `get_comments`'s comments: a bare array from v1.12.0,
 * `{ comments, method }` from the hosted server.
 */
export function commentsOf<T>(reply: unknown): T[] {
	if (Array.isArray(reply)) return reply as T[];
	const wrapped = (reply as { comments?: unknown } | null)?.comments;
	return Array.isArray(wrapped) ? (wrapped as T[]) : [];
}

/** Why the card can't read GitHub now, or null when the server is running. */
export function serverNotice(): string | null {
	const server = githubServer();
	if (!server) return 'Add GitHub in Settings → MCP servers.';
	if (!server.enabled) return 'Turn on GitHub in Settings → MCP servers.';
	if (mcpState(server.id).status.type !== 'Ready') return 'Start GitHub in Settings → MCP servers.';
	return null;
}

/**
 * One tool call, its reply's text. Throws on a tool error or a question.
 * Also used by Notebooks' File as GitHub issue (`github/issues.ts`).
 */
export async function callGitHubTool(name: string, args: Record<string, unknown>): Promise<string> {
	const server = githubServer();
	if (!server) throw new Error('No GitHub server is set up.');
	const outcome = await invoke<McpCallOutcome>('mcp_call_tool', {
		id: server.id,
		name,
		arguments: args,
		inputResponses: null,
		requestState: null
	});
	return outcomeText(outcome);
}

/** A tool reply's text. Exported for the tests. */
export function outcomeText(outcome: McpCallOutcome): string {
	if (outcome.type !== 'complete') {
		throw new Error('GitHub asked for input; open it from a chat instead.');
	}
	const text = Array.isArray(outcome.content)
		? (outcome.content as { type?: string; text?: string }[])
				.filter((c) => c.type === 'text' && typeof c.text === 'string')
				.map((c) => c.text)
				.join('')
		: '';
	if (outcome.isError) throw new Error(text || 'GitHub returned an error.');
	return text;
}

/** A tool reply's JSON. Exported for the tests. */
export function parseOutcome<T>(outcome: McpCallOutcome): T {
	return JSON.parse(outcomeText(outcome)) as T;
}
