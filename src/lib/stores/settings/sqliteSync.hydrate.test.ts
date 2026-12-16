import { describe, expect, it } from 'vitest';
import { hydratedSettings } from '#lib/stores/settings/sqliteSync.ts';

describe('the settings a page starts from', () => {
	const before = { codeLastRoot: '/home/tim/app', ttsVoice: 'af_sky', shellSelection: 'bash' };

	it("in a browser, takes the server's and none of another user's", () => {
		const next = hydratedSettings(before, { theme: 'dark' }, true);
		expect(next).toEqual({ theme: 'dark', shellSelection: 'bash' });
		expect(next).not.toHaveProperty('codeLastRoot');
	});

	it("in a browser, the server's value wins over a kept one", () => {
		expect(hydratedSettings(before, { codeLastRoot: '/srv/bob' }, true).codeLastRoot).toBe(
			'/srv/bob'
		);
	});

	it('in the window, keeps the keys of sections SQLite has not written yet', () => {
		expect(hydratedSettings(before, { theme: 'dark' }, false)).toEqual({
			...before,
			theme: 'dark'
		});
	});
});
