import { imageModelsFor } from '#lib/testing/imageModels.ts';
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';

// Every integration on, so a lean turn has every reason to offer more than it
// should: email that can send, calendar, contacts, screen, image, music and
// video backends, the sandbox, writable memory and an enabled MCP server.
const lean = vi.hoisted(() => ({ on: true, files: false }));

vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		overDefaults: true,
		settings: () => ({
			leanMode: lean.on,
			leanFileWrites: lean.files,
			screenCaptureEnabled: true,
			imageModels: imageModelsFor('comfyui'),
			musicBackendKind: 'toolchest',
			videoModels: [
				{
					id: 'v',
					name: 'v',
					backend: 'llama-toolchest',
					url: '',
					keyId: null,
					model: 'v',
					options: {},
					caps: null,
					capsAt: null,
					renamed: false
				}
			],
			sandboxEnabled: true,
			agentFeedbackEnabled: true
		}),
		hasEnabledEmailAccount: () => true,
		hasSendableEmailAccount: () => true,
		hasEnabledCalendarAccount: () => true,
		hasEnabledContactsAccount: () => true,
		startableMcpServers: () => [
			{
				id: 'lean-srv',
				label: 'GitHub',
				enabled: true,
				source: { kind: 'catalog', entryId: 'github' },
				secrets: {},
				toolEnabled: {},
				proxyUse: 'auto',
				setupComplete: true,
				addonProjects: [],
				access: { chat: true, code: true, shell: false }
			}
		]
	})
);
vi.mock('#lib/stores/memory.svelte.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/stores/memory.svelte.ts')>()),
	memoryActive: () => true
}));
vi.mock('#lib/sandbox/availability.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/sandbox/availability.ts')>()),
	pythonRuntimeMissing: () => false
}));

import { getToolSchemas } from '#lib/agent/tools/index.ts';
import { registerMcpTools, unregisterMcpServer } from '#lib/agent/tools/mcp.ts';
import {
	LEAN_CHAT_TOOLS,
	LEAN_SCHEMA_BUDGET_CHARS,
	LEAN_WRITE_SCHEMA_BUDGET_CHARS,
	LEAN_WRITE_TOOLS
} from './_leanProfile';

/** A Chat turn with a working folder and everything a lean tool could need. */
const CHAT = {
	hasWorkingDir: true,
	interactive: true,
	visionSupported: true,
	deepResearch: false,
	hasSkills: true,
	skillNames: ['notes'],
	skillFileNames: ['notes'],
	taskOwner: 'chat:1'
};

const names = (opts: Parameters<typeof getToolSchemas>[0]) =>
	getToolSchemas(opts).map((s) => s.function.name);

describe('lean mode tool profile', () => {
	beforeEach(() => {
		lean.on = true;
		lean.files = false;
		registerMcpTools(
			'lean-srv',
			'GitHub',
			[
				{
					name: 'list_pull_requests',
					title: null,
					description: 'does list_pull_requests',
					inputSchema: { type: 'object' },
					annotations: null
				}
			],
			['list_pull_requests']
		);
	});
	afterEach(() => unregisterMcpServer('lean-srv'));

	it('offers a Chat turn exactly the lean tools', () => {
		expect(names(CHAT).sort()).toEqual([...LEAN_CHAT_TOOLS].sort());
	});

	it('keeps the lean schemas within the budget', () => {
		const chars = getToolSchemas(CHAT).reduce((n, s) => n + JSON.stringify(s).length, 0);
		expect(chars).toBeLessThanOrEqual(LEAN_SCHEMA_BUDGET_CHARS);
	});

	it('adds the text and document writers with Lean + files, within its budget', () => {
		lean.files = true;
		expect(names(CHAT).sort()).toEqual([...LEAN_CHAT_TOOLS, ...LEAN_WRITE_TOOLS].sort());
		const chars = getToolSchemas(CHAT).reduce((n, s) => n + JSON.stringify(s).length, 0);
		expect(chars).toBeLessThanOrEqual(LEAN_WRITE_SCHEMA_BUDGET_CHARS);
	});

	it('ignores Lean + files while lean mode is off', () => {
		lean.on = false;
		const full = names(CHAT).sort();
		lean.files = true;
		expect(names(CHAT).sort()).toEqual(full);
	});

	it('still drops what the turn cannot use', () => {
		const offered = names({ ...CHAT, hasWorkingDir: false, visionSupported: false });
		expect(offered.some((n) => n.startsWith('fs_'))).toBe(false);
		expect(offered).toContain('web_search');
	});

	it('leaves Code, Shell, jobs and allowlisted turns alone', () => {
		const code = { hasWorkingDir: true, interactive: true, codeMode: true };
		const shell = { hasWorkingDir: true, interactive: true, shellMode: true };
		const job = { hasWorkingDir: true, interactive: false };
		const allow = { hasWorkingDir: true, toolAllowlist: ['fs_write_text', 'web_search'] };
		// The notebook tools follow the Notebooks tab, which lean mode hides,
		// not the lean profile: notebook.offered.test.ts.
		const notNotebook = (n: string) => !n.startsWith('notebook_');
		const leanSets = [code, shell, job, allow].map((o) => names(o).filter(notNotebook).sort());
		const leanJob = names(job);
		lean.on = false;
		const fullSets = [code, shell, job, allow].map((o) => names(o).filter(notNotebook).sort());
		expect(leanSets).toEqual(fullSets);
		expect(leanSets[2]).toContain('fs_write_text');
		expect(leanJob.filter((n) => !notNotebook(n))).toEqual([]);
	});

	it('changes nothing for Chat with lean mode off', () => {
		lean.on = false;
		const offered = names(CHAT);
		expect(offered).toContain('run_python');
		expect(offered).toContain('fs_write_document');
		expect(offered.some((n) => n.includes('list_pull_requests'))).toBe(true);
	});
});
