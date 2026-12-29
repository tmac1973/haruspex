/**
 * Approval prompt for MCP tool calls. Same pattern as
 * codeCommandApproval.svelte.ts: the executor calls `askMcpApproval` before
 * running anything not provably read-only, the call returns a Promise, a card
 * mounted in the chat view renders the pending request, and the user's button
 * choice resolves it.
 *
 * Choices:
 *   - allow_once:   run it, ask again next time
 *   - allow_always: run it and stop asking for this tool on this server,
 *                   remembered across restarts
 *   - deny:         don't run; the tool returns a denial the model can act on,
 *                   rather than throwing
 *
 * Asks wait their turn (`approvalQueue.svelte.ts`): several turns, or
 * another computer's prompt (plan/archive/instance-sync/), can ask at once.
 *
 * # Why "always" is per tool, per server
 *
 * Not per server: a user who approves `create_issue` has said nothing about
 * `delete_repository`. Not global either — the same tool name means different
 * things on different servers. The pair is the smallest unit the user actually
 * reasoned about when they clicked.
 */

import type { McpToolAnnotations } from '#lib/ipc/gen/McpToolAnnotations.ts';
import { forgetItem, loadJson } from '#lib/persist.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import { commit, getSettings, type McpAlwaysAllow } from '#lib/stores/settings.ts';
import { createApprovalQueue, type PromptOrigin } from '#lib/stores/approvalQueue.svelte.ts';

export type McpApprovalChoice = 'allow_once' | 'allow_always' | 'deny';

export interface McpApprovalRequest {
	/** The configured server's id — the key half of an "always" decision. */
	serverId: string;
	/** Its human label, for the card. */
	serverLabel: string;
	/** The tool's own name, without the `mcp__server__` prefix. */
	toolName: string;
	description: string | null;
	annotations: McpToolAnnotations | null;
	/** The arguments the model actually passed, shown verbatim. */
	args: Record<string, unknown>;
	/** Asked about every time: nothing allowed before covers it, and no answer does later. */
	alwaysAsk?: boolean;
	/** What this call will do, when core has worked it out. */
	why?: string | null;
	/** The session whose turn asks, by core's id. */
	sessionId?: string | null;
	/** Another computer's tool, asked about here; its grant is kept there. */
	origin?: PromptOrigin;
}

const queue = createApprovalQueue<McpApprovalRequest, McpApprovalChoice>();

/**
 * Ask whether a tool may run. Asks wait their turn; one aborted (its turn
 * stopped, or answered on its own computer) leaves the queue as a deny.
 */
export function askMcpApproval(
	request: McpApprovalRequest,
	signal?: AbortSignal
): Promise<McpApprovalChoice> {
	return queue.ask(request, { signal, abortResult: 'deny' });
}

export function getPendingMcpApproval(): McpApprovalRequest | null {
	return queue.current();
}

export function resolveMcpApproval(choice: McpApprovalChoice): void {
	queue.resolve(choice);
}

/**
 * Where "always" decisions were kept before they moved into settings. Read
 * once, moved, and removed (`adoptStoredApprovals`).
 */
const LEGACY_ALWAYS_KEY = 'haruspex.mcp.alwaysAllow';

/**
 * Written as an escape, not a literal: a raw NUL byte in source is invisible in
 * a diff and in most editors, and survives an edit only by luck.
 */
const PAIR_SEP = '\u0000';

// Kept in settings (Settings → MCP servers), not the window's storage: a turn
// core runs without the window reads the same list (`tools::mcp` in
// haruspex-core), so a tool allowed here doesn't ask again there.
// A malformed entry is dropped, so the user is asked again.
const allowed = (): McpAlwaysAllow[] =>
	(getSettings().integrations.mcp.alwaysAllow ?? []).filter(
		(a) => typeof a?.serverId === 'string' && typeof a?.toolName === 'string'
	);

function saveAllowed(alwaysAllow: McpAlwaysAllow[]): void {
	const settings = getSettings();
	commit({
		...settings,
		integrations: {
			...settings.integrations,
			mcp: { ...settings.integrations.mcp, alwaysAllow }
		}
	});
}

export function isAlwaysAllowed(serverId: string, toolName: string): boolean {
	return allowed().some((a) => a.serverId === serverId && a.toolName === toolName);
}

export function rememberAlwaysAllow(serverId: string, toolName: string): void {
	// Remote control can't change integrations; there it is Allow once.
	if (!isTauriRuntime() || isAlwaysAllowed(serverId, toolName)) return;
	saveAllowed([...allowed(), { serverId, toolName }]);
}

/**
 * Forget every remembered approval for one server. Called when a server is
 * removed or reinstalled: the same server id coming back with a different
 * toolset must not inherit approvals the user gave the old one.
 */
export function forgetServerApprovals(serverId: string): void {
	const kept = allowed().filter((a) => a.serverId !== serverId);
	if (kept.length !== allowed().length) saveAllowed(kept);
}

/** Drop every remembered approval. Exposed for Settings and for tests. */
export function forgetAllApprovals(): void {
	if (allowed().length > 0) saveAllowed([]);
}

/**
 * Move "always" decisions this window kept in its own storage into settings,
 * once settings have loaded. A corrupt entry is dropped: the user is asked
 * again rather than not asked.
 */
export function adoptStoredApprovals(): void {
	const legacy = loadJson<string[]>(
		LEGACY_ALWAYS_KEY,
		(v) => (Array.isArray(v) ? v.filter((k): k is string => typeof k === 'string') : null),
		[]
	);
	if (legacy.length === 0) return;
	const moved = legacy.flatMap((key) => {
		const [serverId, toolName] = key.split(PAIR_SEP);
		return serverId && toolName && !isAlwaysAllowed(serverId, toolName)
			? [{ serverId, toolName }]
			: [];
	});
	if (moved.length > 0) saveAllowed([...allowed(), ...moved]);
	forgetItem(LEGACY_ALWAYS_KEY);
}

/**
 * Whether a tool may run without asking.
 *
 * `readOnlyHint === true` is the only thing that skips the prompt. Anything
 * else prompts — including, deliberately, **absent annotations**. MCP servers
 * are arbitrary third-party programs; the absence of a claim about safety is
 * not a claim of safety, and defaulting an unannotated tool to "harmless" would
 * put the least-documented servers on the most permissive path.
 */
export function requiresApproval(annotations: McpToolAnnotations | null | undefined): boolean {
	return annotations?.readOnlyHint !== true;
}

/** Why a tool without any annotations is asked about. */
export const MCP_TOOL_UNKNOWN = 'This server does not say whether the tool changes anything.';

/**
 * What the server says of a tool that is worth telling, in plain words that
 * follow "This tool". `readOnlyHint` never is: a read-only tool isn't asked about.
 */
export function mcpToolHints(annotations: McpToolAnnotations | null | undefined): string[] {
	const out: string[] = [];
	if (annotations?.destructiveHint === true) out.push('may delete or overwrite things');
	if (annotations?.idempotentHint === false) out.push('has an effect each time it runs');
	if (annotations?.openWorldHint === true) out.push('reaches services outside this machine');
	return out;
}
