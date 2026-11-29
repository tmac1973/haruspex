import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, within } from '@testing-library/svelte';
import type { InferenceBackendConfig, SavedServer } from '#lib/stores/settings.ts';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);

import SavedServersSection from './SavedServersSection.svelte';
import { updateSettings } from '#lib/stores/settings.ts';
import { findServer, modelFacts, serverKeyId } from '#lib/stores/savedServers.ts';

const BOX = 'http://box:3000';
const OTHER = 'http://other:8080';
const M = 'MiniMax-M3.1-Flash';

const box: SavedServer = {
	url: BOX,
	name: 'Box',
	apiKeyId: 'k1',
	hidden: false,
	models: {
		[M]: {
			contextSize: 196608,
			contextSource: 'manual',
			vision: true,
			visionSource: 'probe',
			updatedAt: 1
		},
		'qwen3.8-27b': {
			contextSize: 131072,
			contextSource: 'probe',
			vision: false,
			visionSource: 'probe',
			updatedAt: 1
		},
		blank: {
			contextSize: null,
			contextSource: null,
			vision: null,
			visionSource: null,
			updatedAt: 1
		}
	}
};
const other: SavedServer = { url: OTHER, name: '', apiKeyId: null, hidden: false, models: {} };
const openrouter: SavedServer = {
	url: 'https://openrouter.ai/api',
	name: '',
	apiKeyId: 'k2',
	hidden: true,
	models: {}
};

function config(): InferenceBackendConfig {
	return {
		mode: 'remote',
		remoteBaseUrl: BOX,
		remoteServers: [box, other, openrouter],
		remoteApiKey: '',
		remoteModelId: M,
		remoteBackendKind: 'openai-compat',
		remoteEngine: null,
		remoteSampling: null,
		remoteReasoning: null,
		remoteParallel: null,
		allowParallelInference: false,
		openrouterKeyStatus: null,
		openrouterKeyStatusAt: null,
		openrouterReasoningEffort: null,
		remoteProfiles: {}
	};
}

/** The section, fed back each config it commits, as Settings → Inference does. */
function section() {
	let current = config();
	const props = {
		config: current,
		onConfigChange: (next: InferenceBackendConfig) => {
			current = next;
			view.rerender({ ...props, config: next });
		}
	};
	const view = render(SavedServersSection, { props });
	return { latest: () => current, view };
}

const card = (url: string) => document.querySelector(`[data-url="${url}"]`) as HTMLElement;

beforeEach(() => {
	updateSettings({
		apiKeys: [
			{ id: 'k1', name: 'MiniMax', value: 'sk-1' },
			{ id: 'k2', name: 'Other', value: 'sk-2' }
		]
	});
});

describe('SavedServersSection', () => {
	it('lists each server and its models, but not OpenRouter', () => {
		section();
		expect(document.querySelectorAll('[data-url]')).toHaveLength(2);
		const b = within(card(BOX));
		expect(b.getByText('Box')).toBeTruthy();
		expect(b.getByText('Active')).toBeTruthy();
		expect(b.getByText('MiniMax')).toBeTruthy();
		expect((b.getByLabelText(`Context size for ${M}`) as HTMLInputElement).value).toBe('196608');
		expect(b.getByText('Typed')).toBeTruthy();
		expect(b.getByText('Probed')).toBeTruthy();
		expect(b.getByText('Not set')).toBeTruthy();
		expect(b.getAllByText('Vision')).toHaveLength(1);
		const o = within(card(OTHER));
		expect(o.getByText('other:8080')).toBeTruthy();
		expect(o.getByText('No key')).toBeTruthy();
		expect(screen.queryByText('https://openrouter.ai/api')).toBeNull();
	});

	it('saves an edited size as typed, and clears it when emptied', async () => {
		const s = section();
		const field = screen.getByLabelText('Context size for qwen3.8-27b');
		await fireEvent.change(field, { target: { value: '65536' } });
		expect(modelFacts(s.latest(), BOX, 'qwen3.8-27b')).toMatchObject({
			contextSize: 65536,
			contextSource: 'manual'
		});
		await fireEvent.change(field, { target: { value: '' } });
		expect(modelFacts(s.latest(), BOX, 'qwen3.8-27b')?.contextSize).toBeNull();
	});

	it('forgets one model', async () => {
		const s = section();
		await fireEvent.click(screen.getByRole('button', { name: `Forget ${M}` }));
		expect(modelFacts(s.latest(), BOX, M)).toBeNull();
		expect(modelFacts(s.latest(), BOX, 'qwen3.8-27b')).not.toBeNull();
	});

	it('renames a server and changes its key', async () => {
		const s = section();
		await fireEvent.click(screen.getByRole('button', { name: 'Edit other:8080' }));
		await fireEvent.change(screen.getByLabelText('Server name'), { target: { value: 'Rig' } });
		expect(findServer(s.latest(), OTHER)?.name).toBe('Rig');
		const key = within(card(OTHER)).getByRole('combobox');
		await fireEvent.change(key, { target: { value: 'k2' } });
		expect(serverKeyId(s.latest(), OTHER)).toBe('k2');
	});

	it('asks before removing a server', async () => {
		const s = section();
		await fireEvent.click(screen.getByRole('button', { name: 'Remove other:8080' }));
		expect(findServer(s.latest(), OTHER)).toBeDefined();
		await fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
		expect(findServer(s.latest(), OTHER)).toBeDefined();
		await fireEvent.click(screen.getByRole('button', { name: 'Remove other:8080' }));
		const dialog = screen.getByRole('dialog');
		await fireEvent.click(within(dialog).getByRole('button', { name: 'Remove' }));
		expect(findServer(s.latest(), OTHER)).toBeUndefined();
		expect(s.latest().remoteBaseUrl).toBe(BOX);
	});

	it('clears the active Server URL when the active server is removed', async () => {
		const s = section();
		await fireEvent.click(screen.getByRole('button', { name: 'Remove Box' }));
		await fireEvent.click(
			within(screen.getByRole('dialog')).getByRole('button', { name: 'Remove' })
		);
		expect(findServer(s.latest(), BOX)).toBeUndefined();
		expect(s.latest().remoteBaseUrl).toBe('');
		expect(findServer(s.latest(), 'https://openrouter.ai/api')).toBeDefined();
	});

	it('offers Use on each server but the active one', () => {
		section();
		expect(screen.queryByRole('button', { name: 'Use Box' })).toBeNull();
		expect(screen.getByRole('button', { name: `Use ${new URL(OTHER).host}` })).toBeTruthy();
	});

	it('makes a server active, picking the model used there last', async () => {
		const later: SavedServer = {
			...other,
			models: {
				old: { ...box.models.blank, updatedAt: 1 },
				recent: { ...box.models.blank, updatedAt: 5 }
			}
		};
		let next: InferenceBackendConfig | null = null;
		render(SavedServersSection, {
			props: {
				config: { ...config(), remoteServers: [box, later] },
				onConfigChange: (c: InferenceBackendConfig) => (next = c)
			}
		});
		await fireEvent.click(screen.getByRole('button', { name: `Use ${new URL(OTHER).host}` }));
		expect(next).toMatchObject({ remoteBaseUrl: OTHER, remoteModelId: 'recent' });
	});

	it('keeps the model when the server it switches to has it saved', async () => {
		let next: InferenceBackendConfig | null = null;
		const cfg = { ...config(), remoteBaseUrl: OTHER };
		render(SavedServersSection, {
			props: { config: cfg, onConfigChange: (c: InferenceBackendConfig) => (next = c) }
		});
		await fireEvent.click(screen.getByRole('button', { name: 'Use Box' }));
		expect(next).toMatchObject({ remoteBaseUrl: BOX, remoteModelId: M });
	});
});
