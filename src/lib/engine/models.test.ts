import { describe, it, expect, vi, beforeEach } from 'vitest';

const mocks = vi.hoisted(() => ({ probe: vi.fn() }));
const settings = vi.hoisted(() => ({
	activeLocalModelFilename: 'Qwen3.5-9B-Q4_K_M.gguf',
	inferenceBackend: {
		mode: 'remote',
		remoteBaseUrl: 'http://box:3000',
		remoteModelId: 'qwen3.8-flash',
		remoteApiKey: 'inline-secret',
		remoteServers: [
			{
				url: 'http://box:3000',
				name: '',
				apiKeyId: 'k1',
				hidden: false,
				models: {
					'MiniMax-M3.1-Flash': {
						contextSize: 196608,
						contextSource: 'manual',
						vision: null,
						visionSource: null,
						updatedAt: 1
					}
				}
			},
			{ url: 'http://rig:8080', name: 'Rig', apiKeyId: null, hidden: false, models: {} },
			{
				url: 'https://openrouter.ai/api',
				name: '',
				apiKeyId: 'k2',
				hidden: true,
				models: {
					'x/y': {
						contextSize: 200000,
						contextSource: 'probe',
						vision: true,
						visionSource: 'probe',
						updatedAt: 1
					}
				}
			}
		],
		remoteProfiles: {
			openrouter: {
				remoteBaseUrl: 'https://openrouter.ai/api',
				remoteModelId: 'x/y',
				remoteApiKey: 'sk-or'
			}
		}
	}
}));

vi.mock('#lib/inferenceProbe.ts', () => ({ probeInferenceServer: mocks.probe }));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings,
		getApiKeys: () => [
			{ id: 'k1', name: 'Box', value: 'secret-1' },
			{ id: 'k2', name: 'OpenRouter', value: 'secret-2' }
		]
	})
);

import { dispatchModels } from './models.ts';

beforeEach(() => mocks.probe.mockReset());

describe('models', () => {
	it('lists what Settings has, the saved options, servers and keys by name, never a key', async () => {
		const out = await dispatchModels({ type: 'models.list' });
		expect(out).toEqual({
			settings: {
				mode: 'remote',
				model: 'qwen3.8-flash',
				baseUrl: 'http://box:3000',
				modelId: 'qwen3.8-flash',
				apiKeyId: 'k1'
			},
			profiles: {
				generic: null,
				openrouter: {
					baseUrl: 'https://openrouter.ai/api',
					modelId: 'x/y',
					apiKeyId: 'k2',
					contextSize: 200000
				}
			},
			servers: [
				{
					url: 'http://box:3000',
					name: 'box:3000',
					apiKeyId: 'k1',
					models: [{ id: 'MiniMax-M3.1-Flash', contextSize: 196608, vision: null }]
				},
				{ url: 'http://rig:8080', name: 'Rig', apiKeyId: null, models: [] }
			],
			apiKeys: [
				{ id: 'k1', name: 'Box' },
				{ id: 'k2', name: 'OpenRouter' }
			]
		});
		expect(JSON.stringify(out)).not.toMatch(/secret|sk-or/);
	});

	it("probes a server's models with a key named by id", async () => {
		mocks.probe.mockResolvedValue({
			base_url: 'http://box:3000',
			kind: 'toolchest',
			engine: 'vllm',
			default_context_size: 262144,
			models: [
				{
					id: 'qwen',
					display_name: 'Qwen',
					context_size: 262144,
					vision_supported: true,
					loaded: true
				}
			]
		});
		const out = (await dispatchModels({
			type: 'models.probe',
			baseUrl: ' http://box:3000 ',
			apiKeyId: 'k1'
		})) as { models: unknown[] };
		expect(mocks.probe).toHaveBeenCalledWith('http://box:3000', 'k1');
		expect(out.models).toEqual([
			{ id: 'qwen', name: 'Qwen', contextSize: 262144, visionSupported: true, loaded: true }
		]);
	});

	it('refuses a probe without an address, or with a key it has not got', async () => {
		await expect(dispatchModels({ type: 'models.probe', baseUrl: 'box' })).rejects.toThrow(
			'takes a baseUrl'
		);
		await expect(
			dispatchModels({ type: 'models.probe', baseUrl: 'http://box', apiKeyId: 'nope' })
		).rejects.toThrow('no API key nope');
	});

	it("refuses to send a key to a server it isn't saved for", async () => {
		await expect(
			dispatchModels({ type: 'models.probe', baseUrl: 'http://attacker:80', apiKeyId: 'k1' })
		).rejects.toThrow("API key k1 isn't saved for http://attacker");
		await expect(
			dispatchModels({ type: 'models.probe', baseUrl: 'http://rig:8080', apiKeyId: 'k2' })
		).rejects.toThrow("API key k2 isn't saved for http://rig:8080");
		expect(mocks.probe).not.toHaveBeenCalled();
	});
});
