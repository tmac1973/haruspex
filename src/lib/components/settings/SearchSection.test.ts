import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/svelte';

const h = vi.hoisted(() => ({
	asked: [] as string[],
	answer: (async () => null) as () => Promise<string | null>
}));

vi.mock('#lib/ipc/transport.ts', async (importOriginal) => ({
	...(await importOriginal<object>()),
	isTauriRuntime: () => false,
	callRpc: (cmd: string) => {
		h.asked.push(cmd);
		return cmd === 'search_browser_version' ? h.answer() : Promise.resolve(null);
	}
}));

import SearchSection from '#lib/components/settings/SearchSection.svelte';
import { updateSettings } from '#lib/stores/settings.ts';

const asks = () => h.asked.filter((cmd) => cmd === 'search_browser_version').length;

describe('browser-assisted search, set from a web page', () => {
	beforeEach(() => {
		h.asked = [];
		updateSettings({ searchProvider: 'browser' });
	});

	it('names the browser the computer found', async () => {
		h.answer = async () => 'Chromium 156.0.8078.159 built on Debian GNU/Linux 13 (trixie)';
		render(SearchSection);
		const hint = await screen.findByText(/^Searches run in Chromium 156 on the computer/);
		expect(hint.title).toContain('156.0.8078.159');
	});

	it('says what to install when there is none', async () => {
		h.answer = async () => null;
		render(SearchSection);
		await screen.findByText(/^No browser found\. Install Chrome or Chromium/);
	});

	it('claims neither when the computer does not answer', async () => {
		h.answer = async () => {
			throw new Error('Unknown command');
		};
		render(SearchSection);
		await screen.findByText('Searches run in a browser on the computer Haruspex runs on.');
	});

	it('looks only once the provider is chosen', async () => {
		updateSettings({ searchProvider: 'auto' });
		h.answer = async () => 'Google Chrome 151.0.7922.137';
		render(SearchSection);
		expect(asks()).toBe(0);
		await fireEvent.change(screen.getByLabelText('Search provider:'), {
			target: { value: 'browser' }
		});
		await screen.findByText(/^Searches run in Google Chrome 151 on/);
		expect(asks()).toBe(1);
	});
});
