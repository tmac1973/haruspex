/**
 * `load_tools` and `use_tool`, the two tools deferred loading adds to a turn
 * (`_deferred.ts`). Neither is offered by the registry's filters:
 * `splitTurnTools` adds them to a turn that defers.
 */

import { registerTool, getDisplayLabel } from '#lib/agent/tools/registry.ts';
import { toolResult, toolError } from '#lib/agent/tools/types.ts';
import { registeredMcpServers } from '#lib/agent/tools/mcp.ts';
import {
	LOAD_TOOLS_SCHEMA,
	USE_TOOL,
	USE_TOOL_SCHEMA,
	familyResult
} from '#lib/agent/tools/_deferred.ts';
import { loadCoveringSkillsForTools } from '#lib/agent/tools/_skillGate.ts';

/** Where the user turns a family on, for a family this turn is not offered. */
const TURN_ON: Record<string, string> = {
	documents: 'They need a working folder.',
	email: 'The user can connect an account in Settings → Integrations.',
	calendar: 'The user can connect an account in Settings → Integrations.',
	contacts: 'The user can connect an account in Settings → Integrations.',
	images: 'The user can choose an image model in Settings → Image generation.',
	music: 'The user can turn it on in Settings → Music generation.',
	'video-gen': 'The user can turn it on in Settings → Video generation.',
	video: 'They need a working folder and Settings → Video editing.'
};

registerTool({
	category: 'tools-load',
	schema: LOAD_TOOLS_SCHEMA,
	execute: async (args, ctx) => {
		const id = typeof args.family === 'string' ? args.family.trim() : '';
		const family = ctx.deferredTools?.find((f) => f.id === id);
		if (family) {
			const toolNames = family.schemas.map((s) => s.function.name);
			const skillBlocks = await loadCoveringSkillsForTools(toolNames, ctx);
			const body =
				skillBlocks.length > 0
					? `${familyResult(family)}\n\n${skillBlocks.join('\n\n')}`
					: familyResult(family);
			return toolResult(body);
		}
		const offered = ctx.deferredTools?.map((f) => f.id).join(', ') || 'none';
		const mcpHint =
			id.startsWith('mcp:') && ctx.interactive && !ctx.subtask && !(ctx.shellMode && !ctx.codeMode)
				? ctx.codeMode && !ctx.shellMode
					? ' The user can turn this server on in the session’s Extras menu (or Settings → MCP servers).'
					: ' The user can enable it in Settings → MCP servers.'
				: '';
		const hint = TURN_ON[id] ? ` ${TURN_ON[id]}` : mcpHint;
		return toolResult(
			toolError(
				`The ${id || '(no family)'} tools are not available in this conversation.${hint} Families you can load: ${offered}.`
			)
		);
	},
	displayLabel: (args) => `Loaded ${familyName(String(args.family ?? ''))} tools`
});

// Reached only when the parser could not unwrap the call (`unwrapUseTool`):
// a well-formed call runs the named tool directly.
registerTool({
	category: 'tools-load',
	schema: USE_TOOL_SCHEMA,
	execute: async (args) => {
		const named = typeof args.name === 'string' && args.name.trim() !== '';
		// Seen live: `{"arguments": {"arguments": {...}}}`, the tool's own
		// arguments wrapped twice and no name, so say which part was missing.
		const missing = named ? '' : ' It got no name.';
		return toolResult(
			toolError(
				`${USE_TOOL} needs name, a tool that load_tools gave you, and arguments, an object of its parameters.${missing} ` +
					`Call it as ${USE_TOOL} {"name": "<tool>", "arguments": {…}}, with the arguments wrapped once.`
			)
		);
	},
	displayLabel: (args) =>
		typeof args.name === 'string' && args.name !== USE_TOOL
			? getDisplayLabel(args.name, unwrapArgs(args.arguments))
			: 'Calling a loaded tool'
});

/** A family as the step list names it: an MCP server by its label. */
function familyName(id: string): string {
	if (!id.startsWith('mcp:')) return id;
	return registeredMcpServers().find((s) => `mcp:${s.id}` === id)?.label ?? 'MCP';
}

function unwrapArgs(raw: unknown): Record<string, unknown> {
	if (raw && typeof raw === 'object' && !Array.isArray(raw)) return raw as Record<string, unknown>;
	return {};
}
