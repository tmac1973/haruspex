import { beforeEach, describe, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';

const mocks = vi.hoisted(() => ({
	apiKeysReady: vi.fn(async () => {}),
	getApiKeyValue: vi.fn<(id: string | null | undefined) => string | undefined>(() => undefined)
}));

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);

vi.mock('#lib/stores/apiKeySecrets.ts', () => ({
	apiKeysReady: mocks.apiKeysReady
}));

vi.mock('#lib/stores/settings.ts', async (orig) => ({
	...(await orig<typeof import('#lib/stores/settings.ts')>()),
	getApiKeyValue: mocks.getApiKeyValue
}));

import { updateSettings } from '#lib/stores/settings.ts';
import { markApiKeyProblem } from '#lib/stores/apiKeyMemory.ts';
import {
	backendLabel,
	listsNoModels,
	pickProbedModel,
	probeInferenceServer,
	probedModelCaps,
	type NormalizedModel
} from '#lib/inferenceProbe.ts';

beforeEach(() => {
	vi.clearAllMocks();
	mocks.getApiKeyValue.mockReturnValue(undefined);
});

describe('backendLabel', () => {
	it('names a toolchest by the engine its status reports', () => {
		expect(backendLabel('llama-toolchest', 'vllm')).toBe('toolchest (vLLM)');
		expect(backendLabel('llama-toolchest', 'llama.cpp')).toBe('toolchest (llama.cpp)');
		expect(backendLabel('llama-toolchest', 'sglang')).toBe('toolchest (SGLang)');
		expect(backendLabel('llama-toolchest', 'mlx')).toBe('toolchest (mlx)');
	});

	it('says just toolchest when the server names no engine', () => {
		expect(backendLabel('llama-toolchest')).toBe('toolchest');
		expect(backendLabel('llama-toolchest', null)).toBe('toolchest');
	});

	it('names the other backends', () => {
		expect(backendLabel('llama-server')).toBe('llama-server');
		expect(backendLabel('openai-compat')).toBe('OpenAI-compatible');
		expect(backendLabel('ollama')).toBe('Ollama');
		expect(backendLabel('bedrock')).toBe('Amazon Bedrock');
		expect(backendLabel('openrouter')).toBe('OpenRouter');
		expect(backendLabel(null)).toBe('Unknown');
	});
});

describe('listsNoModels', () => {
	it('is a chat-only server or a Bedrock key that may not list, with no models', () => {
		expect(listsNoModels({ kind: 'openai-compat', models: [] })).toBe(true);
		expect(listsNoModels({ kind: 'bedrock', models: [] })).toBe(true);
		expect(listsNoModels({ kind: 'llama-toolchest', models: [] })).toBe(false);
		expect(listsNoModels({ kind: 'bedrock', models: [{ id: 'm' } as NormalizedModel] })).toBe(
			false
		);
	});
});

describe('pickProbedModel', () => {
	const models = [
		{ id: 'first', loaded: false },
		{ id: 'loaded-one', loaded: true },
		{ id: 'selected', loaded: null }
	];

	it('keeps the current model when still listed', () => {
		expect(pickProbedModel(models, 'selected')?.id).toBe('selected');
	});

	it('prefers the first loaded model when current is absent or missing', () => {
		expect(pickProbedModel(models, 'missing')?.id).toBe('loaded-one');
		expect(pickProbedModel(models, null)?.id).toBe('loaded-one');
	});

	it('falls back to the first model when none is loaded, or undefined when empty', () => {
		expect(
			pickProbedModel(
				[
					{ id: 'a', loaded: false },
					{ id: 'b', loaded: null }
				],
				null
			)?.id
		).toBe('a');
		expect(pickProbedModel([], 'a')).toBeUndefined();
	});
});

describe('probedModelCaps', () => {
	const base: NormalizedModel = {
		id: 'm1',
		display_name: 'Model 1',
		context_size: 32768,
		vision_supported: true,
		loaded: true,
		parallel: null,
		reasoning: null,
		sampling: null
	};

	it('returns positive context sizes and explicit vision flags', () => {
		expect(probedModelCaps(base)).toEqual({ contextSize: 32768, vision: true });
		expect(probedModelCaps({ ...base, context_size: 0, vision_supported: false })).toEqual({
			contextSize: null,
			vision: false
		});
		expect(probedModelCaps(undefined)).toEqual({ contextSize: null, vision: null });
	});
});

describe('probeInferenceServer', () => {
	it('refuses to probe without a picked key the secret store could not give back', async () => {
		updateSettings({ apiKeys: [{ id: 'lost', name: 'Bedrock', value: '', stored: true }] });
		markApiKeyProblem('lost', 'missing');
		await expect(probeInferenceServer('http://h', 'lost')).rejects.toThrow(
			'The API key "Bedrock" is missing from the secret store. Enter it again in Settings → API keys.'
		);
		expect(invoke).not.toHaveBeenCalled();
	});

	it('waits for apiKeysReady and prefers the stored named key over inlineKey', async () => {
		mocks.getApiKeyValue.mockReturnValue('stored-secret');
		vi.mocked(invoke).mockResolvedValue({ base_url: 'http://h', kind: 'ollama', models: [] });

		await probeInferenceServer('http://h', 'key-1', 'inline-secret');

		expect(mocks.apiKeysReady).toHaveBeenCalledTimes(1);
		expect(mocks.getApiKeyValue).toHaveBeenCalledWith('key-1');
		expect(invoke).toHaveBeenCalledWith('probe_inference_server', {
			baseUrl: 'http://h',
			apiKey: 'stored-secret'
		});
	});

	it('falls back to inlineKey and sends null when blank', async () => {
		vi.mocked(invoke).mockResolvedValue({ base_url: 'http://h', kind: 'ollama', models: [] });

		await probeInferenceServer('http://h', null, 'inline-secret');
		expect(invoke).toHaveBeenCalledWith('probe_inference_server', {
			baseUrl: 'http://h',
			apiKey: 'inline-secret'
		});

		await probeInferenceServer('http://h', null, '');
		expect(invoke).toHaveBeenLastCalledWith('probe_inference_server', {
			baseUrl: 'http://h',
			apiKey: null
		});
	});
});
