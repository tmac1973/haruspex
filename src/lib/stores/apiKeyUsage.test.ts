import { describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);

import { keyUsageLabels } from './apiKeyUsage';
import { getSettings, type AppSettings, type SavedServer } from './settings';
import type { ApiKeyReference } from '#lib/ipc/gen/ApiKeyReference.ts';

const server = (url: string, apiKeyId: string | null, over: Partial<SavedServer> = {}) => ({
	url,
	name: '',
	apiKeyId,
	hidden: false,
	models: {},
	...over
});

function fixture(): AppSettings {
	const s = getSettings();
	return {
		...s,
		imageModels: [{ name: 'Flux', keyId: 'k1' }],
		videoModels: [{ name: 'Wan', keyId: null }],
		imageUpscalers: [{ name: 'ESRGAN', keyId: 'k3' }],
		videoUpscalers: [],
		musicToolchestApiKeyId: 'k1',
		speechServerApiKeyId: null,
		codeHelperConfig: { search: { rerank: { url: 'http://r', model: 'm', keyId: 'k3' } } },
		inferenceBackend: {
			...s.inferenceBackend,
			mode: 'remote',
			remoteBaseUrl: 'http://box:3000',
			remoteServers: [
				server('http://box:3000', 'k1'),
				server('http://rig:8080', 'k2', { name: 'Rig' }),
				server('https://openrouter.ai/api', 'k3', { hidden: true })
			]
		}
	} as unknown as AppSettings;
}

const ref = (
	kind: 'job' | 'code_session',
	baseUrl: string,
	apiKeyId: string | null = null
): ApiKeyReference => ({ kind, id: '1', name: 'x', baseUrl, apiKeyId });

describe('keyUsageLabels', () => {
	it('names the Settings sections and saved servers that hold each key', () => {
		const uses = keyUsageLabels(fixture(), []);
		expect(uses.get('k1')).toEqual(['Image generation: Flux', 'Music generation', 'Inference']);
		expect(uses.get('k2')).toEqual(['Server: Rig']);
		expect(uses.get('k3')).toEqual(['Image upscaler: ESRGAN', 'Search helper', 'OpenRouter']);
	});

	it('counts jobs and sessions that name a key or follow their server’s', () => {
		const uses = keyUsageLabels(fixture(), [
			ref('job', 'http://box:3000/v1'),
			ref('job', 'http://other:9000', 'k1'),
			ref('job', 'http://rig:8080', 'k1'),
			ref('code_session', 'http://rig:8080'),
			ref('code_session', 'http://unsaved:1')
		]);
		expect(uses.get('k1')).toContain('3 jobs');
		expect(uses.get('k2')).toEqual(['Server: Rig', '1 Code session']);
	});

	it('has nothing for a key nothing names', () => {
		expect(keyUsageLabels(fixture(), []).get('k9')).toBeUndefined();
	});
});
