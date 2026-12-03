import { describe, expect, it } from 'vitest';
import '#lib/agent/tools/index.ts';
import { registeredToolNames, toolCategory } from '#lib/agent/tools/registry/store.ts';
import {
	CODE_DOCUMENT_TOOLS,
	CODE_ONLY_FS,
	CODE_TOOLS,
	IMAGE_TOOLS,
	SAVING_TOOLS,
	SHELL_FS_READS,
	SHELL_INTERACTIVE_TOOLS,
	SONG_TOOLS
} from '#lib/agent/tools/registry/policy.ts';
import { CODE_TAB_ONLY, CODE_TAB_DESCRIPTIONS } from '#lib/agent/tools/_codeTabProfile.ts';
import { LEAN_CHAT_TOOLS, LEAN_WRITE_TOOLS } from '#lib/agent/tools/_leanProfile.ts';
import { CHAT_CORE, CODE_CORE, TOOL_FAMILIES } from '#lib/agent/tools/_families.ts';

describe('tools registry policy invariants', () => {
	const registered = new Set(registeredToolNames());

	it('registers built-in tools with non-empty categories', () => {
		expect(registered.size).toBeGreaterThan(20);
		for (const name of registered) {
			expect(toolCategory(name), `missing category for ${name}`).toBeTruthy();
		}
	});

	it.each([
		['IMAGE_TOOLS', IMAGE_TOOLS],
		['SONG_TOOLS', SONG_TOOLS],
		['SAVING_TOOLS', SAVING_TOOLS],
		['SHELL_FS_READS', SHELL_FS_READS],
		['CODE_TOOLS', CODE_TOOLS],
		['CODE_DOCUMENT_TOOLS', CODE_DOCUMENT_TOOLS],
		['CODE_ONLY_FS', CODE_ONLY_FS],
		['SHELL_INTERACTIVE_TOOLS', SHELL_INTERACTIVE_TOOLS],
		['CODE_TAB_ONLY', CODE_TAB_ONLY],
		['LEAN_CHAT_TOOLS', LEAN_CHAT_TOOLS],
		['LEAN_WRITE_TOOLS', LEAN_WRITE_TOOLS],
		['CHAT_CORE', CHAT_CORE],
		['CODE_CORE', CODE_CORE]
	] as const)('%s contains only registered tool names (no orphans)', (_label, set) => {
		const orphans = [...set].filter((name) => !registered.has(name));
		expect(orphans).toEqual([]);
	});

	it('CODE_TAB_DESCRIPTIONS overrides only registered tools', () => {
		const orphans = Object.keys(CODE_TAB_DESCRIPTIONS).filter((name) => !registered.has(name));
		expect(orphans).toEqual([]);
	});

	it('every built-in family matches at least one registered tool and no tool belongs to two families', () => {
		for (const family of TOOL_FAMILIES) {
			const matches = [...registered].filter((name) => family.has(name, toolCategory(name)!));
			expect(matches.length, `family "${family.id}" matched no registered tools`).toBeGreaterThan(
				0
			);
		}
		for (const name of registered) {
			const cat = toolCategory(name)!;
			const families = TOOL_FAMILIES.filter((f) => f.has(name, cat)).map((f) => f.id);
			expect(
				families.length,
				`tool "${name}" belongs to multiple families: ${families.join(', ')}`
			).toBeLessThanOrEqual(1);
		}
	});
});
