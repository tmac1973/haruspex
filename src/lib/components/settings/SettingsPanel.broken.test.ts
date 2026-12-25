import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen } from '@testing-library/svelte';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore({}, () => [])
);
vi.mock('@tauri-apps/api/event', async () =>
	(await import('#lib/testing/event.ts')).mockTauriEvent()
);
// General is the section the panel always draws first; Email shares its
// category with Calendar.
vi.mock(
	'#lib/components/settings/GeneralSection.svelte',
	() => import('./BrokenSection.fixture.svelte')
);
vi.mock(
	'#lib/components/settings/EmailSection.svelte',
	() => import('./BrokenSection.fixture.svelte')
);

import SettingsPanel from './SettingsPanel.svelte';
import { list } from './BrokenSection.fixture.svelte';

const open = () => render(SettingsPanel, { props: { onclose: () => {} } });
const rail = (name: string) => screen.getByRole('button', { name });

beforeEach(() => {
	localStorage.clear();
	list.names = ['twin', 'twin'];
	vi.spyOn(console, 'error').mockImplementation(() => {});
});
afterEach(() => vi.restoreAllMocks());

describe('a section that throws (#2125)', () => {
	it('says so in its place, and leaves the other sections usable', async () => {
		open();
		const alert = await screen.findByRole('alert');
		expect(alert.textContent).toContain("This section can't be shown.");
		expect(alert.textContent).toContain('each_key_duplicate');
		screen.getByRole('button', { name: 'Report issue' });

		rail('Screen').click();
		await screen.findByText('Screen capture');
		expect(screen.queryByRole('alert')).toBeNull();
	});

	it('shows the section again once it can be drawn', async () => {
		open();
		await screen.findByRole('alert');

		// Still broken: the same message again, not an empty pane.
		screen.getByRole('button', { name: 'Try again' }).click();
		await screen.findByRole('alert');

		list.names = ['one', 'two'];
		(await screen.findByRole('button', { name: 'Try again' })).click();
		await screen.findByText('two');
		await vi.waitFor(() => expect(screen.queryByRole('alert')).toBeNull());
	});

	it('catches one that breaks after it was drawn', async () => {
		list.names = ['one', 'two'];
		open();
		await screen.findByText('two');

		list.names = ['twin', 'twin'];
		await screen.findByRole('alert');
		rail('Screen').click();
		await screen.findByText('Screen capture');
	});

	it('keeps Calendar when Email breaks', async () => {
		list.names = ['one', 'two'];
		open();
		list.names = ['twin', 'twin'];
		rail('Integrations').click();
		await screen.findByRole('alert');
		await screen.findByText('Calendar & Contacts');
	});

	it('names the section in the log', async () => {
		open();
		await screen.findByRole('alert');
		expect(vi.mocked(console.error).mock.calls.flat().join(' ')).toContain('Settings → General');
	});
});
