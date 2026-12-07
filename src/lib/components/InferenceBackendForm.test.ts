import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent } from '@testing-library/svelte';
import type { InferenceBackendConfig, SavedServer } from '#lib/stores/settings.ts';
import type { NormalizedModel, ProbeResult } from '#lib/inferenceProbe.ts';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);

const probe = vi.fn<(...args: unknown[]) => Promise<ProbeResult>>();
vi.mock('#lib/inferenceProbe.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/inferenceProbe.ts')>()),
	probeInferenceServer: (...args: unknown[]) => probe(...args)
}));

import InferenceBackendForm from './InferenceBackendForm.svelte';
import { updateSettings } from '#lib/stores/settings.ts';
import { modelFacts, serverKeyId } from '#lib/stores/savedServers.ts';

const BOX = 'http://box:3000';
const M = 'MiniMax-M3.1-Flash';

function server(url: string, over: Partial<SavedServer> = {}): SavedServer {
	return { url, name: '', apiKeyId: null, hidden: false, models: {}, ...over };
}

function config(over: Partial<InferenceBackendConfig> = {}): InferenceBackendConfig {
	return {
		mode: 'remote',
		remoteBaseUrl: BOX,
		remoteServers: [],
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
		remoteProfiles: {},
		...over
	};
}

const FACTS: SavedServer['models'][string] = {
	contextSize: null,
	contextSource: null,
	vision: null,
	visionSource: null,
	updatedAt: 1
};

function model(id: string, over: Partial<NormalizedModel> = {}): NormalizedModel {
	return {
		id,
		display_name: id,
		context_size: null,
		vision_supported: null,
		loaded: true,
		parallel: null,
		reasoning: null,
		sampling: null,
		...over
	};
}

function answer(models: NormalizedModel[], defaultContext: number | null = null) {
	probe.mockResolvedValue({
		base_url: BOX,
		kind: 'openai-compat',
		models,
		default_context_size: defaultContext,
		notes: '',
		engine: null
	});
}

/** The form, fed back each config it commits, as Settings → Inference does. */
function form(start: InferenceBackendConfig) {
	let current = start;
	const props = {
		config: current,
		onConfigChange: (next: InferenceBackendConfig) => {
			current = next;
			view.rerender({ ...props, config: next });
		}
	};
	const view = render(InferenceBackendForm, { props });
	return { latest: () => current };
}

async function pressProbe() {
	await fireEvent.click(screen.getByRole('button', { name: 'Probe connection' }));
	await vi.waitFor(() => expect(screen.getByLabelText('Context size (tokens)')).toBeTruthy());
}

beforeEach(() => {
	probe.mockReset();
	updateSettings({
		apiKeys: [
			{ id: 'k1', name: 'MiniMax', value: 'sk-1' },
			{ id: 'k2', name: 'Other', value: 'sk-2' }
		]
	});
});

describe('InferenceBackendForm', () => {
	it('lists the saved servers, without OpenRouter, and shows the active one’s key', () => {
		form(
			config({
				remoteServers: [
					server(BOX, { apiKeyId: 'k1' }),
					server('http://other:8080'),
					server('https://openrouter.ai/api', { hidden: true })
				]
			})
		);
		const urls = screen.getByLabelText('Saved server URLs') as HTMLSelectElement;
		expect([...urls.options].map((o) => o.value)).toEqual([BOX, 'http://other:8080', '__other__']);
		expect(screen.queryByPlaceholderText('http://localhost:8080')).toBeNull();
		const key = screen.getAllByRole('combobox').find((s) => s !== urls) as HTMLSelectElement;
		expect(key.value).toBe('k1');
	});

	it('saves a typed context size for this server and model, by hand', async () => {
		answer([model(M)]);
		const f = form(config({ remoteServers: [server(BOX)] }));
		await pressProbe();
		await fireEvent.input(screen.getByLabelText('Context size (tokens)'), {
			target: { value: '196608' }
		});
		expect(modelFacts(f.latest(), BOX, M)).toMatchObject({
			contextSize: 196608,
			contextSource: 'manual'
		});
	});

	it('lets a pressed Probe replace a size typed by hand', async () => {
		answer([model(M, { context_size: 131072, vision_supported: true })]);
		const typed = server(BOX, {
			models: {
				[M]: {
					contextSize: 4096,
					contextSource: 'manual',
					vision: false,
					visionSource: 'manual',
					updatedAt: 1
				}
			}
		});
		const f = form(config({ remoteServers: [typed] }));
		await pressProbe();
		expect(modelFacts(f.latest(), BOX, M)).toMatchObject({
			contextSize: 131072,
			contextSource: 'probe',
			vision: true
		});
		expect(f.latest().remoteBackendKind).toBe('openai-compat');
	});

	it('takes a typed model ID from a server that lists no models', async () => {
		answer([]);
		const f = form(config({ remoteServers: [server(BOX)] }));
		await pressProbe();
		// The model of the server before means nothing to this one.
		const field = screen.getByLabelText<HTMLInputElement>('Model');
		expect(field.tagName).toBe('INPUT');
		expect(field.value).toBe('');
		expect(f.latest().remoteModelId).toBe('');
		await fireEvent.change(field, { target: { value: ' openai.gpt-oss-120b-1:0 ' } });
		expect(f.latest().remoteModelId).toBe('openai.gpt-oss-120b-1:0');
		expect(modelFacts(f.latest(), BOX, 'openai.gpt-oss-120b-1:0')).toMatchObject({
			contextSize: null
		});
		await fireEvent.input(screen.getByLabelText('Context size (tokens)'), {
			target: { value: '131072' }
		});
		expect(modelFacts(f.latest(), BOX, 'openai.gpt-oss-120b-1:0')).toMatchObject({
			contextSize: 131072,
			contextSource: 'manual'
		});
	});

	it('keeps a model typed before when a server that lists none is probed again', async () => {
		answer([]);
		const f = form(config({ remoteServers: [server(BOX, { models: { [M]: FACTS } })] }));
		await pressProbe();
		expect(screen.getByLabelText<HTMLInputElement>('Model').value).toBe(M);
		expect(f.latest().remoteModelId).toBe(M);
	});

	it('keeps a hand-typed size when another model is picked and back', async () => {
		answer([model(M), model('other', { context_size: 32768 })]);
		const f = form(config({ remoteServers: [server(BOX)] }));
		await pressProbe();
		await fireEvent.input(screen.getByLabelText('Context size (tokens)'), {
			target: { value: '196608' }
		});
		const pick = screen.getByLabelText('Model') as HTMLSelectElement;
		await fireEvent.change(pick, { target: { value: 'other' } });
		expect(modelFacts(f.latest(), BOX, 'other')?.contextSize).toBe(32768);
		await fireEvent.change(pick, { target: { value: M } });
		expect(modelFacts(f.latest(), BOX, M)?.contextSize).toBe(196608);
		expect((screen.getByLabelText('Context size (tokens)') as HTMLInputElement).value).toBe(
			'196608'
		);
	});

	it('saves a key picked for a new URL with the server when it is probed', async () => {
		answer([model(M)]);
		const f = form(config({ remoteBaseUrl: '', remoteServers: [] }));
		await fireEvent.input(screen.getByPlaceholderText('http://localhost:8080'), {
			target: { value: `${BOX}/v1` }
		});
		const key = screen
			.getAllByRole('combobox')
			.find((s) => [...(s as HTMLSelectElement).options].some((o) => o.value === 'k1'))!;
		await fireEvent.change(key, { target: { value: 'k1' } });
		expect(f.latest().remoteServers).toEqual([]);
		await pressProbe();
		expect(probe).toHaveBeenCalledWith(`${BOX}/v1`, 'k1', '');
		expect(serverKeyId(f.latest(), BOX)).toBe('k1');
		expect(f.latest().remoteBaseUrl).toBe(BOX);
	});

	it('changes the saved server’s key when another is picked', async () => {
		const f = form(config({ remoteServers: [server(BOX, { apiKeyId: 'k1' })] }));
		const key = screen
			.getAllByRole('combobox')
			.find((s) => (s as HTMLSelectElement).value === 'k1')!;
		await fireEvent.change(key, { target: { value: 'k2' } });
		expect(serverKeyId(f.latest(), BOX)).toBe('k2');
	});

	it('shows a URL field for another server, and has no Add or Remove', async () => {
		form(config({ remoteServers: [server(BOX)] }));
		expect(screen.queryByRole('button', { name: 'Add' })).toBeNull();
		expect(screen.queryByRole('button', { name: 'Remove' })).toBeNull();
		await fireEvent.change(screen.getByLabelText('Saved server URLs'), {
			target: { value: '__other__' }
		});
		const field = screen.getByPlaceholderText('http://localhost:8080') as HTMLInputElement;
		expect(field.value).toBe('');
	});

	it('follows the active URL when it is changed outside the form', async () => {
		const props = { config: config({ remoteServers: [server(BOX)] }), onConfigChange: vi.fn() };
		const view = render(InferenceBackendForm, { props });
		await view.rerender({ ...props, config: config({ remoteBaseUrl: '', remoteServers: [] }) });
		const field = screen.getByPlaceholderText('http://localhost:8080') as HTMLInputElement;
		expect(field.value).toBe('');
		expect(screen.queryByLabelText('Saved server URLs')).toBeNull();
	});

	it('lists a saved server’s models before a probe, and picks one without probing', async () => {
		const saved = (contextSize: number) => ({
			contextSize,
			contextSource: 'probe' as const,
			vision: null,
			visionSource: null,
			updatedAt: 1
		});
		const f = form(
			config({
				remoteServers: [server(BOX, { models: { [M]: saved(196608), qwen: saved(131072) } })]
			})
		);
		const pick = screen.getByLabelText('Model') as HTMLSelectElement;
		expect([...pick.options].map((o) => o.value)).toEqual([M, 'qwen']);
		await fireEvent.change(pick, { target: { value: 'qwen' } });
		expect(f.latest().remoteModelId).toBe('qwen');
		expect(modelFacts(f.latest(), BOX, 'qwen')?.contextSize).toBe(131072);
		expect((screen.getByLabelText('Context size (tokens)') as HTMLInputElement).value).toBe(
			'131072'
		);
		expect(probe).not.toHaveBeenCalled();
	});

	it('follows the active model when it is changed outside the form', async () => {
		const models = {
			[M]: { contextSize: 1, contextSource: null, vision: null, visionSource: null, updatedAt: 1 },
			qwen: { contextSize: 2, contextSource: null, vision: null, visionSource: null, updatedAt: 1 }
		};
		const props = {
			config: config({ remoteServers: [server(BOX, { models })] }),
			onConfigChange: vi.fn()
		};
		const view = render(InferenceBackendForm, { props });
		await view.rerender({
			...props,
			config: config({ remoteServers: [server(BOX, { models })], remoteModelId: 'qwen' })
		});
		expect((screen.getByLabelText('Model') as HTMLSelectElement).value).toBe('qwen');
	});

	it('picks the model used last on a server it switches to', async () => {
		const at = (updatedAt: number) => ({
			contextSize: null,
			contextSource: null,
			vision: null,
			visionSource: null,
			updatedAt
		});
		const other = 'http://other:8080';
		const f = form(
			config({
				remoteServers: [
					server(BOX, { models: { [M]: at(1) } }),
					server(other, { models: { old: at(1), recent: at(5) } })
				]
			})
		);
		await fireEvent.change(screen.getByLabelText('Saved server URLs'), {
			target: { value: other }
		});
		expect(f.latest()).toMatchObject({ remoteBaseUrl: other, remoteModelId: 'recent' });
	});
});
