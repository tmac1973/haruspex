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

import { injectMessageHints, offeredToolNames } from './systemPrompt';

beforeEach(() => {
	settings.values = {
		sandboxEnabled: true,
		customSystemPrompt: '',
		includeImages: true,
		imageModels: [],
		musicBackendKind: 'none'
	};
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
