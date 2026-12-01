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

import { buildSystemPrompt, injectMessageHints } from './systemPrompt';
import { getToolSchemas } from '#lib/agent/tools/index.ts';
import { registerMcpTools, unregisterMcpServer } from '#lib/agent/tools/mcp.ts';
import { leanOffers } from '#lib/agent/tools/_leanProfile.ts';
import { skillsPromptSection } from '#lib/skills/turn.ts';

function leanPrompt(leanFileWrites = false): string {
	return buildSystemPrompt('/home/u/notes', {
		skillsSection: skillsPromptSection({
			catalog: [{ name: 'notes', description: 'Tidy meeting notes', tools: [] }],
			projectRoot: null
		}),
		includeImages: true,
		guide: true,
		feedback: true,
		lean: true,
		leanFileWrites
	}).content as string;
}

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

	it('leaves out the sections for what lean mode turns off', () => {
		const prompt = leanPrompt();
		for (const heading of [
			'EMAIL INTEGRATION',
			'CONNECTED INTEGRATIONS',
			'PYTHON SANDBOX',
			'fs_write_'
		]) {
			expect(prompt).not.toContain(heading);
		}
		expect(prompt).not.toContain('A picture you drew');
	});

	it('keeps search, citations, images, memory and skills', () => {
		const prompt = leanPrompt();
		for (const kept of ['SEARCH RULES', 'INLINE CITATIONS', 'IMAGES', 'SKILLS']) {
			expect(prompt).toContain(kept);
		}
	});

	it('says lean mode is on, and to answer from its tools, not the guide', () => {
		const prompt = leanPrompt();
		expect(prompt).toContain('LEAN MODE:');
		expect(prompt).toContain('answer from the tools you have, not from the guide');
		expect(buildSystemPrompt(null).content as string).not.toContain('LEAN MODE');
	});

	it('tells the model the working folder is for reading', () => {
		expect(leanPrompt()).toContain('You can read files here but not create or change them');
	});

	it('names no tool a lean turn is not offered, with or without files', () => {
		// Every tool any surface offers, with lean mode off in the registry
		// (this file does not turn it on): the prompt may name only lean ones.
		const all = new Set(
			[
				{ hasWorkingDir: true, interactive: true, hasSkills: true, taskOwner: 'chat:1' },
				{ hasWorkingDir: true, interactive: true, codeMode: true },
				{ hasWorkingDir: true, interactive: true, shellMode: true }
			].flatMap((o) => getToolSchemas(o).map((s) => s.function.name))
		);
		for (const files of [false, true]) {
			const prompt = leanPrompt(files);
			const named = [...all].filter((n) => new RegExp(`\\b${n}\\b`).test(prompt));
			expect(named.filter((n) => !leanOffers(n, files))).toEqual([]);
		}
	});

	it('tells a Lean + files turn to write text and documents, not slides', () => {
		const prompt = leanPrompt(true);
		expect(prompt).toContain('fs_write_document');
		expect(prompt).toContain('fs_write_text');
		expect(prompt).toContain('You cannot write spreadsheets or slides');
		expect(prompt).not.toContain('You can read files here but not create');
	});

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
