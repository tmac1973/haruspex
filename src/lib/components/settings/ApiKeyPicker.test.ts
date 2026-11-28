import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent } from '@testing-library/svelte';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);

const addStoredApiKey = vi.fn<(name: string, value: string) => Promise<string>>(
	async () => 'k-new'
);
vi.mock('#lib/stores/apiKeySecrets.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/stores/apiKeySecrets.ts')>()),
	addStoredApiKey: (name: string, value: string) => addStoredApiKey(name, value)
}));

const openSettings = vi.fn();
vi.mock('#lib/stores/settingsNav.svelte.ts', () => ({
	openSettings: (...args: unknown[]) => openSettings(...args)
}));

import ApiKeyPicker from './ApiKeyPicker.svelte';

function picker(selectedId: string | null = null) {
	const onSelect = vi.fn();
	render(ApiKeyPicker, { props: { selectedId, onSelect } });
	return { onSelect, select: screen.getByRole('combobox') as HTMLSelectElement };
}

async function chooseNew(select: HTMLSelectElement) {
	select.value = '__new__';
	await fireEvent.change(select);
}

beforeEach(() => {
	addStoredApiKey.mockClear();
	openSettings.mockClear();
});

describe('ApiKeyPicker', () => {
	it('lists "New key…" last', () => {
		const { select } = picker();
		const options = [...select.options].map((o) => o.textContent);
		expect(options[0]).toBe('No API key');
		expect(options.at(-1)).toBe('New key…');
	});

	it('opens the dialog on "New key…" and keeps the selection meanwhile', async () => {
		const { select, onSelect } = picker();
		await chooseNew(select);
		expect(await screen.findByRole('dialog')).toBeTruthy();
		expect(screen.getByText('New API key')).toBeTruthy();
		expect(select.value).toBe('');
		expect(onSelect).not.toHaveBeenCalled();
	});

	it('adds the key and selects it on Save', async () => {
		const { select, onSelect } = picker();
		await chooseNew(select);
		await fireEvent.input(await screen.findByPlaceholderText('e.g. OpenRouter'), {
			target: { value: ' MiniMax ' }
		});
		await fireEvent.input(screen.getByPlaceholderText('Key value'), {
			target: { value: ' sk-mm-1 ' }
		});
		await fireEvent.click(screen.getByRole('button', { name: 'Save' }));
		await vi.waitFor(() => expect(onSelect).toHaveBeenCalledWith('k-new'));
		expect(addStoredApiKey).toHaveBeenCalledWith('MiniMax', 'sk-mm-1');
		await vi.waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
	});

	it('names a key left unnamed "Untitled"', async () => {
		const { select } = picker();
		await chooseNew(select);
		await fireEvent.input(await screen.findByPlaceholderText('Key value'), {
			target: { value: 'sk-1' }
		});
		await fireEvent.click(screen.getByRole('button', { name: 'Save' }));
		await vi.waitFor(() => expect(addStoredApiKey).toHaveBeenCalledWith('Untitled', 'sk-1'));
	});

	it('asks for a key when Save is pressed with none', async () => {
		const { select, onSelect } = picker();
		await chooseNew(select);
		await fireEvent.click(await screen.findByRole('button', { name: 'Save' }));
		expect(screen.getByRole('alert').textContent).toBe('Enter a key.');
		expect(addStoredApiKey).not.toHaveBeenCalled();
		expect(onSelect).not.toHaveBeenCalled();
	});

	it('warns about a pasted value with a space in it', async () => {
		const { select } = picker();
		await chooseNew(select);
		await fireEvent.input(await screen.findByPlaceholderText('Key value'), {
			target: { value: 'coding - sk-or-v1-abc' }
		});
		expect(screen.getByRole('alert').textContent).toMatch(/Paste only the key/);
	});

	it('changes nothing on Cancel', async () => {
		const { select, onSelect } = picker('');
		await chooseNew(select);
		await fireEvent.click(await screen.findByRole('button', { name: 'Cancel' }));
		await vi.waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
		expect(addStoredApiKey).not.toHaveBeenCalled();
		expect(onSelect).not.toHaveBeenCalled();
		expect(select.value).toBe('');
	});

	it('closes only itself on Escape', async () => {
		const outer = vi.fn();
		window.addEventListener('keydown', outer);
		try {
			const { select } = picker();
			await chooseNew(select);
			const field = await screen.findByPlaceholderText('Key value');
			await fireEvent.keyDown(field, { key: 'Escape' });
			await vi.waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
			expect(outer).not.toHaveBeenCalled();
		} finally {
			window.removeEventListener('keydown', outer);
		}
	});

	it('opens Settings → API keys from the link', async () => {
		picker();
		await fireEvent.click(screen.getByRole('button', { name: 'Manage in Settings → API keys' }));
		expect(openSettings).toHaveBeenCalledWith('apiKeys');
	});

	it('leaves the link out inside a dialog, where Settings would open behind it', async () => {
		const dialog = document.body.appendChild(document.createElement('div'));
		dialog.setAttribute('role', 'dialog');
		render(ApiKeyPicker, { target: dialog, props: { selectedId: null, onSelect: () => {} } });
		await vi.waitFor(() => expect(screen.getByRole('combobox')).toBeTruthy());
		expect(screen.queryByRole('button', { name: /Manage in Settings/ })).toBeNull();
	});
});
