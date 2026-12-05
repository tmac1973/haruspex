import { describe, it, expect, vi, beforeAll, afterAll } from 'vitest';

// Everything the full prompt has a section for is on, so a lean prompt that
// leaks one shows it.
vi.mock('#lib/stores/settings.ts', async (importOriginal) => {
	const { imageModelsFor } = await import('#lib/testing/imageModels.ts');
	return (await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		overDefaults: true,
		settings: () => ({
			customSystemPrompt: '',
			sandboxEnabled: true,
			agentFeedbackEnabled: true,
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
			]
		}),
		hasEnabledEmailAccount: () => true,
		hasSendableEmailAccount: () => true,
		hasEnabledCalendarAccount: () => true,
		hasEnabledContactsAccount: () => true,
		startableMcpServers: () => [
			{
				id: 'lean-prompt-srv',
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
	});
});
vi.mock('#lib/stores/memory.svelte.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/stores/memory.svelte.ts')>()),
	memoryActive: () => true
}));
vi.mock('#lib/sandbox/availability.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/sandbox/availability.ts')>()),
	pythonRuntimeMissing: () => false
}));

import { injectMessageHints } from './systemPrompt';
import { registerMcpTools, unregisterMcpServer } from '#lib/agent/tools/mcp.ts';

describe('buildSystemPrompt — lean', () => {
	beforeAll(() =>
		registerMcpTools(
			'lean-prompt-srv',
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
		)
	);
	afterAll(() => unregisterMcpServer('lean-prompt-srv'));

	it('pushes a Lean + files turn to write the file it was asked for', () => {
		const [msg] = injectMessageHints([{ role: 'user', content: 'Make me a PDF of this' }], {
			workingDir: '/home/u/notes',
			exhaustiveResearch: false,
			lean: true,
			leanFileWrites: true
		});
		expect(msg.content).toContain('fs_write_document');
		expect(msg.content).not.toContain('fs_write_slides');
	});

	it('does not push a lean turn to write a file', () => {
		const [msg] = injectMessageHints([{ role: 'user', content: 'Make me a PDF of this' }], {
			workingDir: '/home/u/notes',
			exhaustiveResearch: false,
			lean: true
		});
		expect(msg.content).not.toContain('fs_write_');
	});
});
