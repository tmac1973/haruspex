import { invoke } from '@tauri-apps/api/core';
import { afterEach, describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, within } from '@testing-library/svelte';
import { invokeRouter } from '#lib/testing/invoke.ts';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);

import ApiKeysSection from './ApiKeysSection.svelte';
import { getSettings, updateInferenceBackend, updateSettings } from '#lib/stores/settings.ts';

function storeKind(kind: string) {
	vi.mocked(invoke).mockImplementation(invokeRouter({ secret_store_kind: kind }, true));
}

describe('ApiKeysSection', () => {
	beforeEach(() => storeKind('keychain'));

	it('warns when a pasted key has a space in it', async () => {
		render(ApiKeysSection);
		const value = screen.getAllByPlaceholderText('Key value').at(-1) as HTMLInputElement;
		expect(screen.queryByRole('alert')).toBeNull();
		await fireEvent.input(value, { target: { value: 'coding - sk-or-v1-abc' } });
		expect(screen.getByRole('alert').textContent).toMatch(/Paste only the key/);
		await fireEvent.input(value, { target: { value: 'sk-or-v1-abc' } });
		expect(screen.queryByRole('alert')).toBeNull();
	});

	it('says nothing about the store when the keychain works', async () => {
		render(ApiKeysSection);
		await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith('secret_store_kind'));
		expect(screen.queryByText(/encrypted file/)).toBeNull();
	});

	it('says so when keys go to the encrypted file', async () => {
		storeKind('file');
		render(ApiKeysSection);
		const note = await screen.findByText(/kept in Haruspex's encrypted file/);
		expect(note.getAttribute('title')).toMatch(/anything that can read your files/);
	});

	it('says so when keys last only until Haruspex closes', async () => {
		storeKind('none');
		render(ApiKeysSection);
		await screen.findByText(/only until Haruspex closes/);
	});

	describe('where each key is used', () => {
		const initialSettings = structuredClone(getSettings());
		afterEach(() => {
			updateSettings({
				apiKeys: initialSettings.apiKeys,
				musicToolchestApiKeyId: initialSettings.musicToolchestApiKeyId
			});
			updateInferenceBackend(initialSettings.inferenceBackend);
		});

		beforeEach(() => {
			vi.mocked(invoke).mockImplementation(
				invokeRouter(
					{
						secret_store_kind: 'keychain',
						api_key_references: [
							{
								kind: 'job',
								id: '1',
								name: 'Nightly',
								baseUrl: 'http://box:3000',
								apiKeyId: null
							}
						]
					},
					true
				)
			);
			updateSettings({
				apiKeys: [
					{ id: 'k1', name: 'MiniMax', value: 'sk-1' },
					{ id: 'k2', name: 'Spare', value: 'sk-2' }
				],
				musicToolchestApiKeyId: 'k1'
			});
			updateInferenceBackend({
				mode: 'local',
				remoteServers: [
					{ url: 'http://box:3000', name: 'Box', apiKeyId: 'k1', hidden: false, models: {} }
				]
			});
		});

		it('says under each key what uses it', async () => {
			render(ApiKeysSection);
			await screen.findByText('Used by: Music generation, Server: Box, 1 job');
			expect(screen.getByText('Not used')).toBeTruthy();
		});

		it('lists the uses before deleting a used key', async () => {
			render(ApiKeysSection);
			await screen.findByText(/^Used by:/);
			await fireEvent.click(screen.getAllByRole('button', { name: 'Delete' })[0]);
			const dialog = await screen.findByRole('dialog');
			expect(
				within(dialog).getByText(/will stop working until another key is picked/)
			).toBeTruthy();
			expect(within(dialog).getByText('1 job')).toBeTruthy();
		});

		it('asks plainly before deleting an unused key', async () => {
			render(ApiKeysSection);
			await screen.findByText('Not used');
			await fireEvent.click(screen.getAllByRole('button', { name: 'Delete' })[1]);
			const dialog = await screen.findByRole('dialog');
			expect(within(dialog).getByText(/The Spare key will be removed/)).toBeTruthy();
		});
	});
});
