import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent } from '@testing-library/svelte';
import type { InferenceBackendConfig, SavedServer } from '#lib/stores/settings.ts';
import type { OpenRouterModel } from '#lib/openrouter.ts';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);

const card = (id: string, context: number, image = false) =>
	({
		id,
		name: id,
		context_length: context,
		architecture: { input_modalities: image ? ['text', 'image'] : ['text'] },
		supported_parameters: ['tools']
	}) as unknown as OpenRouterModel;

const catalog = vi.hoisted(() => ({ models: null as OpenRouterModel[] | null }));
vi.mock('#lib/stores/openrouterCatalog.svelte.ts', () => ({
	getOpenRouterCatalog: () => catalog.models,
	refreshOpenRouterCatalog: async () => catalog.models ?? []
}));

import OpenRouterForm from './OpenRouterForm.svelte';
import { updateSettings } from '#lib/stores/settings.ts';
import { modelFacts, serverKeyId } from '#lib/stores/savedServers.ts';

const OR = 'https://openrouter.ai/api';
const M = 'x/y';

function config(servers: SavedServer[]): InferenceBackendConfig {
	return {
		mode: 'remote',
		remoteBaseUrl: OR,
		remoteServers: servers,
		remoteApiKey: '',
		remoteModelId: M,
		remoteBackendKind: 'openrouter',
		remoteEngine: null,
		remoteSampling: null,
		remoteReasoning: null,
		remoteParallel: null,
		allowParallelInference: true,
		openrouterKeyStatus: null,
		openrouterKeyStatusAt: null,
		openrouterReasoningEffort: null,
		remoteProfiles: {}
	};
}

function form(start: InferenceBackendConfig) {
	let current = start;
	const props = {
		config: current,
		onConfigChange: (next: InferenceBackendConfig) => {
			current = next;
			view.rerender({ ...props, config: next });
		}
	};
	const view = render(OpenRouterForm, { props });
	return { latest: () => current };
}

beforeEach(() => {
	catalog.models = [card(M, 200000, true)];
	updateSettings({ apiKeys: [{ id: 'k-or', name: 'OpenRouter', value: 'sk-or' }] });
});

describe('OpenRouterForm', () => {
	it("keeps its key on OpenRouter's hidden saved entry", async () => {
		const f = form(config([]));
		const key = screen
			.getAllByRole('combobox')
			.find((s) => [...(s as HTMLSelectElement).options].some((o) => o.value === 'k-or'))!;
		await fireEvent.change(key, { target: { value: 'k-or' } });
		expect(serverKeyId(f.latest(), OR)).toBe('k-or');
		expect(f.latest().remoteServers[0].hidden).toBe(true);
	});

	it("fills the model card's size and vision, but keeps a size typed by hand", async () => {
		const f = form(config([]));
		await fireEvent.click(screen.getByRole('button', { name: 'Refresh' }));
		await vi.waitFor(() =>
			expect(modelFacts(f.latest(), OR, M)).toMatchObject({
				contextSize: 200000,
				contextSource: 'probe',
				vision: true
			})
		);
		await fireEvent.input(screen.getByLabelText('Context size (tokens)'), {
			target: { value: '65536' }
		});
		expect(modelFacts(f.latest(), OR, M)).toMatchObject({
			contextSize: 65536,
			contextSource: 'manual'
		});
		await fireEvent.click(screen.getByRole('button', { name: 'Refresh' }));
		await new Promise((r) => setTimeout(r, 0));
		expect(modelFacts(f.latest(), OR, M)?.contextSize).toBe(65536);
	});
});
