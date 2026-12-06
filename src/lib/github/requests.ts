/**
 * Who the GitHub token belongs to, for Home's GitHub card (`home/github.ts`).
 * Model-free: it calls the catalog's GitHub MCP server directly. The tool
 * name and reply shape are github-mcp-server v1.12.0's.
 *
 * Throws on a tool error.
 */
import { callGitHubTool, githubServer } from '#lib/github/mcp.ts';
import { mcpState } from '#lib/stores/mcpServers.svelte.ts';

async function call<T>(name: string, args: Record<string, unknown>): Promise<T> {
	return JSON.parse(await callGitHubTool(name, args)) as T;
}

// Bookkeeping, never rendered: kept while the server stays in the same Ready
// state, so a restart (perhaps with another token) reads it again.
let owner: { login: string; status: unknown } | null = null;

/** The GitHub token owner's login. */
export async function ownerLogin(): Promise<string> {
	const server = githubServer();
	const status = server ? mcpState(server.id).status : null;
	if (status?.type !== 'Ready') owner = null;
	else if (owner && owner.status === status) return owner.login;
	const { login } = await call<{ login?: string }>('get_me', {});
	if (!login) throw new Error('GitHub did not say who the token belongs to.');
	owner = status?.type === 'Ready' ? { login, status } : null;
	return login;
}

export function _resetForTests(): void {
	owner = null;
}
