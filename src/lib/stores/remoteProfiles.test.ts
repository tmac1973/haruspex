import { describe, it, expect } from 'vitest';
import { withRemoteOption, currentRemoteOption } from './remoteProfiles';
import { OPENROUTER_BASE_URL } from '#lib/openrouter.ts';
import { serverKeyId, withServerKey } from '#lib/stores/savedServers.ts';
import type { InferenceBackendConfig, SavedServer } from './settings';

const server = (url: string, apiKeyId: string | null = null): SavedServer => ({
	url,
	name: '',
	apiKeyId,
	hidden: url === OPENROUTER_BASE_URL,
	models: {}
});

const base: InferenceBackendConfig = {
	mode: 'remote',
	remoteBaseUrl: 'http://compute:3000',
	remoteServers: [server('http://compute:3000', 'key_local'), server('http://other:8080')],
	remoteApiKey: '',
	remoteModelId: 'qwen3.8-27b',
	remoteBackendKind: 'llama-toolchest',
	remoteEngine: 'vllm',
	remoteSampling: null,
	remoteReasoning: null,
	remoteParallel: 4,
	allowParallelInference: true,
	openrouterKeyStatus: null,
	openrouterKeyStatusAt: null,
	openrouterReasoningEffort: null,
	remoteProfiles: {}
};

/** The key a request to the active server would carry. */
const activeKey = (cfg: InferenceBackendConfig) => serverKeyId(cfg, cfg.remoteBaseUrl);

describe('withRemoteOption', () => {
	it('opens OpenRouter fresh the first time, with no key carried over', () => {
		const or = withRemoteOption(base, 'openrouter');
		expect(or).toMatchObject({
			remoteBaseUrl: OPENROUTER_BASE_URL,
			remoteBackendKind: 'openrouter',
			remoteEngine: null,
			remoteModelId: ''
		});
		expect(activeKey(or)).toBeNull();
		expect(currentRemoteOption(or)).toBe('openrouter');
	});

	it('gives each option back its own server, key and model', () => {
		let cfg = withRemoteOption(base, 'openrouter');
		cfg = {
			...withServerKey(cfg, OPENROUTER_BASE_URL, 'key_or'),
			remoteModelId: 'google/gemma-4-31b-it'
		};
		cfg = withRemoteOption(cfg, 'generic');
		expect(cfg).toMatchObject({
			remoteBaseUrl: 'http://compute:3000',
			remoteModelId: 'qwen3.8-27b',
			remoteBackendKind: 'llama-toolchest',
			remoteEngine: 'vllm',
			remoteParallel: 4
		});
		expect(activeKey(cfg)).toBe('key_local');
		cfg = withRemoteOption(cfg, 'openrouter');
		expect(cfg).toMatchObject({ remoteModelId: 'google/gemma-4-31b-it' });
		expect(activeKey(cfg)).toBe('key_or');
	});

	it('is a no-op when the fields already belong to the target', () => {
		expect(withRemoteOption(base, 'generic')).toBe(base);
	});

	it('opens generic Remote on the first saved server that is not OpenRouter', () => {
		const onOr: InferenceBackendConfig = {
			...base,
			remoteBaseUrl: OPENROUTER_BASE_URL,
			remoteBackendKind: 'openrouter',
			remoteServers: [server(OPENROUTER_BASE_URL, 'key_or'), server('http://other:8080')]
		};
		const generic = withRemoteOption(onOr, 'generic');
		expect(generic).toMatchObject({
			remoteBaseUrl: 'http://other:8080',
			remoteBackendKind: null
		});
		expect(activeKey(generic)).toBeNull();
	});
});
