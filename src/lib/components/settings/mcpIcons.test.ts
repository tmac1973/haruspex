import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';
import { MCP_ICONS, mcpIcon } from './mcpIcons';

describe('catalog icons', () => {
	it('has one for every icon the bundled catalog names', () => {
		// A typo in the catalog would otherwise quietly draw the plug.
		const catalog = JSON.parse(
			readFileSync(resolve(__dirname, '../../../../src-tauri/resources/mcp-catalog.json'), 'utf8')
		) as { entries: { id: string; icon?: string }[] };
		for (const entry of catalog.entries) {
			expect(Object.keys(MCP_ICONS), `entry ${entry.id}`).toContain(entry.icon);
		}
	});

	it('draws the plug for a name it does not know, or none', () => {
		expect(mcpIcon('no-such-icon')).toBe(MCP_ICONS.plug);
		expect(mcpIcon(null)).toBe(MCP_ICONS.plug);
		expect(mcpIcon(undefined)).toBe(MCP_ICONS.plug);
		expect(mcpIcon('globe')).toBe(MCP_ICONS.globe);
	});
});
