import { describe, it, expect, vi, beforeEach } from 'vitest';

/**
 * A prompt section that teaches a tool goes only to a turn that has the tool.
 * A job's allowlist, a remote guest's web tools, or a switched-off feature
 * must not leave the model reading about Python, email or pictures it can't
 * make.
 */

const settings = vi.hoisted(() => ({
	values: {} as Record<string, unknown>
}));

vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => settings.values,
		overDefaults: true,
		hasEnabledEmailAccount: () => true,
		hasSendableEmailAccount: () => true,
		hasEnabledCalendarAccount: () => true,
		hasEnabledContactsAccount: () => false
	})
);

import { buildSystemPrompt, injectMessageHints, offeredToolNames } from './systemPrompt';
import { imageModel } from '#lib/testing/imageModels.ts';

const prompt = (offered?: string[], opts: Parameters<typeof buildSystemPrompt>[1] = {}) =>
	String(
		buildSystemPrompt('/work', {
			...opts,
			offered: offered && new Set(offered)
		}).content
	);

beforeEach(() => {
	settings.values = {
		sandboxEnabled: true,
		customSystemPrompt: '',
		includeImages: true,
		imageModels: [],
		musicBackendKind: 'none'
	};
});

describe('buildSystemPrompt with the turn’s tools', () => {
	it('follows Settings when the caller does not say', () => {
		const text = prompt();
		expect(text).toContain('PYTHON SANDBOX');
		expect(text).toContain('EMAIL INTEGRATION');
		expect(text).toContain('CONNECTED INTEGRATIONS: Email, Calendar');
		expect(text).toContain('call fs_write_document');
	});

	it('leaves out what a turn of web tools cannot use', () => {
		const text = prompt(['web_search', 'fetch_url', 'research_url'], {
			guide: true,
			feedback: true
		});
		expect(text).not.toContain('PYTHON SANDBOX');
		expect(text).not.toContain('run_python');
		expect(text).not.toContain('EMAIL INTEGRATION');
		expect(text).not.toContain('CONNECTED INTEGRATIONS');
		expect(text).not.toContain('fs_write_document');
		expect(text).not.toContain('haruspex_docs');
		expect(text).toContain('SEARCH RULES');
	});

	it('teaches each tool the turn has', () => {
		const text = prompt(
			['run_python', 'email_list_recent', 'calendar_list_events', 'haruspex_docs'],
			{
				guide: true
			}
		);
		expect(text).toContain('PYTHON SANDBOX');
		expect(text).toContain('EMAIL INTEGRATION');
		expect(text).toContain('CONNECTED INTEGRATIONS: Email, Calendar');
		expect(text).toContain('haruspex_docs');
		// email_compose isn't offered, so the prompt doesn't send the model to it.
		expect(text).not.toContain('email_compose');
		expect(prompt(['email_list_recent', 'email_compose'])).toContain('use email_compose');
	});

	it('says a drawn picture is the image only to a turn with the image tools', () => {
		settings.values.imageModels = [imageModel('comfyui')];
		const opts = { includeImages: true };
		expect(prompt(['generate_image'], opts)).toContain('A picture you drew');
		expect(prompt(['web_search'], opts)).not.toContain('A picture you drew');
		// A turned-off image model doesn't count: no entry is on.
		settings.values.imageModels = [{ ...imageModel('comfyui'), disabled: true }];
		expect(prompt(undefined, opts)).not.toContain('A picture you drew');
	});

	it('names in lean mode only what is set up', () => {
		const lean = prompt(undefined, { lean: true });
		expect(lean).not.toMatch(/pictures|music/);
		expect(lean).toContain('Python');
		settings.values.sandboxEnabled = false;
		expect(prompt(undefined, { lean: true })).not.toContain('Python');
	});
});

describe('offeredToolNames', () => {
	it('counts deferred families’ tools as offered', () => {
		const tool = (name: string) => ({ type: 'function' as const, function: { name } });
		const names = offeredToolNames({
			tools: [tool('web_search'), tool('load_tools')],
			deferredTools: [{ id: 'email', line: 'email', schemas: [tool('email_list_recent')] }]
		} as never);
		expect([...names].sort()).toEqual(['email_list_recent', 'load_tools', 'web_search']);
	});
});

describe('injectMessageHints file-output hint', () => {
	const ask = [{ role: 'user' as const, content: 'Make a PDF report of the results' }];
	const hint = () =>
		String(injectMessageHints(ask, { workingDir: '/work', exhaustiveResearch: false })[0].content);

	it('names run_python only while the sandbox is on', () => {
		expect(hint()).toContain('Do NOT use run_python');
		settings.values.sandboxEnabled = false;
		expect(hint()).not.toContain('run_python');
		expect(hint()).toContain('fs_write_document');
	});
});
