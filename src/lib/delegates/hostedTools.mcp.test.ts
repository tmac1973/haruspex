import { describe, expect, it, vi } from 'vitest';

const schema = (name: string) => ({
	type: 'function' as const,
	function: { name, description: name, parameters: { type: 'object' } }
});

vi.mock('#lib/agent/tools/index.ts', () => ({
	getToolSchemas: () => [
		schema('fs_read_text'),
		schema('propose_job'),
		schema('mcp__srv1__browser_take_screenshot')
	]
}));

import { desktopTurnOptions } from './hostedTools.ts';

describe('desktopTurnOptions with an MCP server on', () => {
	it("hosts the turn's MCP tools, so they ask and show as the window's do", () => {
		const options = desktopTurnOptions({ messages: [], workingDir: null, interactive: true });
		const hosted = (options.hostedTools as { function: { name: string } }[]).map(
			(t) => t.function.name
		);
		expect(hosted).toEqual(['propose_job', 'mcp__srv1__browser_take_screenshot']);
		expect(options.mcpTools).toEqual(['mcp__srv1__browser_take_screenshot']);
	});
});
