import { describe, it, expect, vi, beforeEach } from 'vitest';

const store = vi.hoisted(() => ({ settings: {} as Record<string, unknown> }));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => store.settings
	})
);

import { assertKeyBound, assertNoNewKeyBindings, keyBindings } from './keyBinding.ts';

beforeEach(() => {
	store.settings = {
		inferenceBackend: {
			remoteServers: [{ url: 'https://openrouter.ai/api', apiKeyId: 'or' }]
		},
		generationServers: [{ kind: 'comfyui', url: 'http://comfy:8188/', keyId: 'cf' }],
		imageModels: [{ id: 'a', url: 'http://box:3000', keyId: null }]
	};
});

describe('keyBindings', () => {
	it('finds every key id with the address beside it, at any depth', () => {
		expect(
			keyBindings({
				a: [{ keyId: 'k1', url: 'http://x/' }],
				b: { nested: { apiKeyId: 'k2', baseUrl: 'http://y' } },
				c: { model_remote_api_key_id: 'k3', model_remote_base_url: 'http://z' },
				d: { keyId: null, url: 'http://none' },
				e: { keyId: 'k4' }
			})
		).toEqual(new Set(['k1\nhttp://x', 'k2\nhttp://y', 'k3\nhttp://z', 'k4\n']));
	});
});

describe('assertKeyBound', () => {
	it('lets a key go only where Settings pairs it, ignoring a trailing slash', () => {
		expect(() => assertKeyBound('or', 'https://openrouter.ai/api/')).not.toThrow();
		expect(() => assertKeyBound('cf', 'http://comfy:8188')).not.toThrow();
		expect(() => assertKeyBound('or', 'http://attacker')).toThrow(
			"API key or isn't saved for http://attacker"
		);
		expect(() => assertKeyBound('cf', 'https://openrouter.ai/api')).toThrow();
	});

	it('takes no key anywhere, and a pairing the caller already holds', () => {
		expect(() => assertKeyBound(null, 'http://anywhere')).not.toThrow();
		expect(() => assertKeyBound(' ', 'http://anywhere')).not.toThrow();
		expect(() => assertKeyBound('own', 'http://mine', ['own\nhttp://mine'])).not.toThrow();
	});

	it('never puts a credential from the address in its message', () => {
		expect(() => assertKeyBound('or', 'http://user:pw@attacker/v1?token=x')).toThrow(
			"isn't saved for http://attacker/v1:"
		);
	});
});

describe('assertNoNewKeyBindings', () => {
	it('refuses only a pairing that neither side nor Settings has', () => {
		const before = { keyId: 'j', url: 'http://job' };
		expect(() => assertNoNewKeyBindings(before, { keyId: 'j', url: 'http://job/' })).not.toThrow();
		expect(() =>
			assertNoNewKeyBindings(null, { keyId: 'or', url: 'https://openrouter.ai/api' })
		).not.toThrow();
		expect(() => assertNoNewKeyBindings(before, { keyId: 'j', url: 'http://else' })).toThrow(
			"API key j isn't saved for http://else"
		);
		expect(() => assertNoNewKeyBindings(null, [{ keyId: 'or' }])).toThrow(
			"API key or isn't saved for a server with no address"
		);
	});
});
