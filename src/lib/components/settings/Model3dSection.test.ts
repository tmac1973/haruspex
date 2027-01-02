import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor, within } from '@testing-library/svelte';
import { invoke } from '@tauri-apps/api/core';
import { invokeRouter } from '#lib/testing/invoke.ts';
import type { Model3dEntry } from '#lib/model3d/types.ts';

vi.mock('@tauri-apps/api/event', async () =>
	(await import('#lib/testing/event.ts')).mockTauriEvent()
);
vi.mock('#lib/stores/apiKeySecrets.ts', () => ({ apiKeysReady: () => Promise.resolve() }));

const settings = vi.hoisted(() => ({
	model3dModels: [] as Model3dEntry[],
	rigModels: [] as Model3dEntry[],
	generationServers: [] as { kind: string; url: string; keyId: string | null }[],
	inferenceBackend: { mode: 'local', remoteBaseUrl: '', remoteBackendKind: null }
}));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => settings,
		updateSettings: vi.fn((patch: object) => Object.assign(settings, patch))
	})
);

import Model3dSection from './Model3dSection.svelte';

/** `/v1/models` on a llama-toolchest with TRELLIS.2 and SkinTokens. */
const LISTED = {
	data: [
		{
			id: 'trellis2-4b-q8',
			owned_by: 'llama-toolchest',
			meta: { kind: '3d', state: 'stopped', api: ['3d.jobs'], max_resolution: 1536 }
		},
		{
			id: 'skintokens-f16',
			owned_by: 'llama-toolchest',
			meta: {
				kind: 'rig',
				state: 'stopped',
				api: ['3d.rig.jobs'],
				bone_names: ['mixamo', 'godot', 'none']
			}
		}
	]
};

beforeEach(() => {
	settings.model3dModels = [];
	settings.rigModels = [];
	settings.generationServers = [];
	vi.mocked(invoke).mockImplementation(invokeRouter({ toolchest_json: LISTED }));
});

describe('Settings → 3D generation', () => {
	it.each([
		['3D models', 'model3dModels', 'trellis2-4b-q8', 'Up to resolution 1536'],
		['Rigging models', 'rigModels', 'skintokens-f16', 'Mixamo or Godot bone names']
	] as const)('adds to %s the one model its server has', async (title, list, id, line) => {
		render(Model3dSection);
		await fireEvent.click(screen.getByRole('button', { name: `Add to ${title}` }));
		const address = screen.getByLabelText('Server address:');
		await fireEvent.input(address, { target: { value: 'http://box:3000' } });
		await fireEvent.blur(address);

		await waitFor(() => expect(settings[list][0]?.model).toBe(id));
		const section = screen.getByRole('heading', { name: title }).closest('section')!;
		await waitFor(() => expect(within(section).getByText(line)).toBeTruthy());
		const other = list === 'rigModels' ? 'model3dModels' : 'rigModels';
		expect(settings[other]).toEqual([]);
	});

	it('says a server has none of a kind by its name', async () => {
		vi.mocked(invoke).mockImplementation(invokeRouter({ toolchest_json: { data: [] } }));
		render(Model3dSection);
		await fireEvent.click(screen.getByRole('button', { name: 'Add to Rigging models' }));
		const address = screen.getByLabelText('Server address:');
		await fireEvent.input(address, { target: { value: 'http://box:3000' } });
		await fireEvent.blur(address);
		await waitFor(() => expect(screen.getByText(/has no rigging models/)).toBeTruthy());
	});
});
