/**
 * One `tools/call` on a running MCP server, outside any chat: no approval and
 * no input round trips. For Home cards that read a server's tools with no
 * model (GitHub, Google Calendar). Chat's calls go through `agent/tools/mcp.ts`.
 */
import { invoke } from '@tauri-apps/api/core';
import type { McpCallOutcome } from '#lib/ipc/gen/McpCallOutcome.ts';

export function callMcpToolDirect(
	serverId: string,
	name: string,
	args: Record<string, unknown>
): Promise<McpCallOutcome> {
	return invoke<McpCallOutcome>('mcp_call_tool', {
		id: serverId,
		name,
		arguments: args,
		inputResponses: null,
		requestState: null
	});
}
