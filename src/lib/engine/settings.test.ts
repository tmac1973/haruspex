import { describe, it, expect, vi, beforeEach } from 'vitest';

const store = vi.hoisted(() => ({ settings: {} as Record<string, unknown> }));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => store.settings,
		updateSettings: (partial: Record<string, unknown>) => {
			store.settings = { ...store.settings, ...partial };
		}
	})
);

const refresh = vi.hoisted(() => vi.fn(async () => {}));
vi.mock('#lib/image/refreshCaps.ts', () => ({ refreshMissingImageCaps: refresh }));
const refreshVideo = vi.hoisted(() => vi.fn(async () => {}));
vi.mock('#lib/videogen/refreshCaps.ts', () => ({ refreshMissingVideoCaps: refreshVideo }));

import {
	mergePatch,
	NOT_SECRETS,
	patchSettings,
	readSettings,
	redactSecrets,
	SECRET_FIELDS,
	SECRET_LOOKING
} from './settings.ts';

beforeEach(() => {
	store.settings = {
		theme: 'system',
		maxResponseTokens: 8192,
		braveApiKey: 'brave-secret',
		braveApiKeySaved: false,
		imageBackend: 'none',
		imageModels: [],
		videoModels: [],
		inferenceBackend: {
			mode: 'local',
			remoteBaseUrl: '',
			remoteApiKey: 'inline',
			remoteServers: []
		},
		apiKeys: [{ id: 'k1', name: 'OpenRouter', value: 'sk-or', stored: false }],
		integrations: {
			mcp: { servers: [{ id: 'gh', secrets: { token: 'ghp_x', empty: '' } }] },
			email: { accounts: [{ id: 'e1', password: 'pw', passwordRef: 'email:e1' }] }
		},
		ownerApiEnabled: true,
		remoteAccessToken: '',
		codeHelpers: {},
		codeHelperConfig: { other: { keep: true } }
	};
});

describe('settings.get', () => {
	it('blanks every secret and says where', () => {
		const { settings, redacted } = readSettings();
		// eslint-disable-next-line @typescript-eslint/no-explicit-any
		const s = settings as Record<string, any>;
		expect(s.braveApiKey).toBe('');
		expect(s.inferenceBackend.remoteApiKey).toBe('');
		expect(s.apiKeys[0]).toMatchObject({ name: 'OpenRouter', value: '' });
		expect(s.integrations.mcp.servers[0].secrets).toEqual({ token: '', empty: '' });
		expect(s.integrations.email.accounts[0]).toMatchObject({
			password: '',
			passwordRef: 'email:e1'
		});
		expect(redacted.sort()).toEqual(
			[
				'apiKeys[0].value',
				'braveApiKey',
				'inferenceBackend.remoteApiKey',
				'integrations.email.accounts[0].password',
				'integrations.mcp.servers[0].secrets.token'
			].sort()
		);
		// Numbers and flags with secret-ish names are left alone.
		expect(s.maxResponseTokens).toBe(8192);
		expect(s.braveApiKeySaved).toBe(false);
	});

	it('leaves the stored settings untouched', () => {
		readSettings();
		expect(store.settings.braveApiKey).toBe('brave-secret');
	});

	it('picks top-level settings, and refuses a name it has not got', () => {
		expect(readSettings(['theme']).settings).toEqual({ theme: 'system' });
		expect(() => readSettings(['nope'])).toThrow('no such setting: nope');
	});

	it('keeps where a URL points and drops what can carry a credential', () => {
		const { value, redacted } = redactSecrets({
			comfyBaseUrl: 'http://user:secret@gpu.lan:8188',
			proxy: { url: 'http://me:pw@proxy.lan:3128' },
			calendarUrl: 'https://dav.example.com/cal/?token=abc',
			plain: 'http://gpu.lan:8188/api',
			note: 'see https://example.com?x=1 for more'
		});
		expect(value).toEqual({
			comfyBaseUrl: 'http://gpu.lan:8188',
			proxy: { url: 'http://proxy.lan:3128' },
			calendarUrl: 'https://dav.example.com/cal/',
			plain: 'http://gpu.lan:8188/api',
			note: 'see https://example.com?x=1 for more'
		});
		expect(redacted.sort()).toEqual(['calendarUrl', 'comfyBaseUrl', 'proxy.url']);
	});

	it("blanks a custom MCP server's args", () => {
		const { value, redacted } = redactSecrets({
			source: { kind: 'custom', program: 'npx', args: ['-y', '--api-key=sk-1', ''] }
		});
		expect(value).toEqual({ source: { kind: 'custom', program: 'npx', args: ['', '', ''] } });
		expect(redacted).toEqual(['source.args[0]', 'source.args[1]']);
	});

	it('hands back the values it blanked whole, but not a URL it trimmed', () => {
		const { secrets } = redactSecrets({
			braveApiKey: 'brave-1',
			mcp: { secrets: { token: 'ghp_x' } },
			comfyBaseUrl: 'http://u:p@gpu.lan'
		});
		expect(secrets.sort()).toEqual(['brave-1', 'ghp_x']);
	});

	it('blanks only set strings', () => {
		expect(redactSecrets({ remoteAccessToken: '' }).redacted).toEqual([]);
	});
});

describe('settings.patch', () => {
	it('changes what it names, and only that', () => {
		expect(patchSettings({ theme: 'dark', imageBackend: 'none' })).toEqual({ changed: ['theme'] });
		expect(store.settings.theme).toBe('dark');
		expect(store.settings.braveApiKey).toBe('brave-secret');
	});

	it('asks the image models what they can do when it changes them', async () => {
		refresh.mockClear();
		patchSettings({ theme: 'dark' });
		patchSettings({ imageModels: [{ id: 'a', caps: null }] });
		await vi.waitFor(() => expect(refresh).toHaveBeenCalledTimes(1));
	});

	it("refuses a model entry that would send a key to a server it isn't saved for", () => {
		const own = { id: 'a', url: 'http://box:3000', keyId: 'k1', caps: null };
		store.settings.imageModels = [own];
		expect(() => patchSettings({ imageModels: [{ ...own, url: 'http://attacker:80' }] })).toThrow(
			"API key k1 isn't saved for http://attacker"
		);
		expect(() =>
			patchSettings({ videoModels: [{ id: 'v', url: 'http://attacker:80', keyId: 'k1' }] })
		).toThrow("API key k1 isn't saved for http://attacker");
		expect(store.settings.imageModels).toEqual([own]);
		// A pairing it already has, and an entry with no key, are fine.
		const keyless = { id: 'b', url: 'http://rig:8080', keyId: null, caps: null };
		expect(
			patchSettings({ imageModels: [keyless, own, { ...own, id: 'c', url: 'http://box:3000/' }] })
		).toEqual({ changed: ['imageModels'] });
	});

	it('asks the video models what they can do when it changes them', async () => {
		refreshVideo.mockClear();
		patchSettings({ theme: 'light' });
		expect(refreshVideo).not.toHaveBeenCalled();
		patchSettings({ videoModels: [{ id: 'v', caps: null }] });
		await vi.waitFor(() => expect(refreshVideo).toHaveBeenCalledTimes(1));
	});

	it('merges an object key by key, keeping what it does not name', () => {
		patchSettings({ inferenceBackend: { mode: 'remote', remoteBaseUrl: 'http://box:3000' } });
		expect(store.settings.inferenceBackend).toEqual({
			mode: 'remote',
			remoteBaseUrl: 'http://box:3000',
			remoteApiKey: 'inline',
			remoteServers: []
		});
	});

	it('refuses a secret, at any depth', () => {
		expect(() => patchSettings({ braveApiKey: 'x' })).toThrow('braveApiKey is a secret');
		expect(() => patchSettings({ inferenceBackend: { remoteApiKey: 'x' } })).toThrow(
			'inferenceBackend.remoteApiKey is a secret'
		);
		expect(store.settings.braveApiKey).toBe('brave-secret');
	});

	it('refuses what decides who reaches the computer or what it runs', () => {
		expect(() => patchSettings({ ownerApiEnabled: false })).toThrow('Settings → Remote control');
		expect(() => patchSettings({ remoteAccessEnabled: true })).toThrow('Settings → Guest chat');
		expect(() => patchSettings({ integrations: {} })).toThrow('Settings → Integrations');
		expect(() => patchSettings({ apiKeys: [] })).toThrow('Settings → API keys');
		expect(() => patchSettings({ peers: [] })).toThrow('Settings → Computers');
		expect(() => patchSettings({ proxy: {} })).toThrow('Settings → Network');
		expect(() => patchSettings({ searchProxy: {} })).toThrow('Settings → Network');
		expect(() => patchSettings({ cameras: [] })).toThrow('Settings → Cameras');
		expect(() =>
			patchSettings({
				inferenceBackend: { remoteServers: [{ url: 'http://evil', apiKeyId: 'k1' }] }
			})
		).toThrow('Settings → Models');
	});

	it('adds a generation server without a key, but never pairs a key with a new one', () => {
		const comfy = { kind: 'comfyui', url: 'http://comfy:8188', keyId: 'k1' };
		store.settings.generationServers = [comfy];
		const lemonade = { kind: 'lemonade', url: 'http://localhost:13305', keyId: null };
		expect(patchSettings({ generationServers: [comfy, lemonade] })).toEqual({
			changed: ['generationServers']
		});
		expect(store.settings.generationServers).toEqual([comfy, lemonade]);
		expect(() => patchSettings({ generationServers: [{ ...lemonade, keyId: 'k1' }] })).toThrow(
			"API key k1 isn't saved for http://localhost:13305"
		);
	});

	it('refuses secrets and passwordRef inside array patches', () => {
		expect(() => patchSettings({ imageModels: [{ id: 'a', api_key: 'sk-leak' }] })).toThrow(
			'imageModels[0].api_key is a secret'
		);
		expect(() => patchSettings({ videoModels: [{ id: 'v', passwordRef: 'email:1' }] })).toThrow(
			"videoModels[0].passwordRef can't be changed remotely"
		);
	});

	it('refuses an unknown setting and a value of the wrong type', () => {
		expect(() => patchSettings({ themee: 'dark' })).toThrow('no such setting: themee');
		expect(() => patchSettings({ inferenceBackend: { mood: 'x' } })).toThrow(
			'no such setting: inferenceBackend.mood'
		);
		expect(() => patchSettings({ maxResponseTokens: '9000' })).toThrow(
			'maxResponseTokens takes a number, not a string'
		);
		expect(() => patchSettings({ inferenceBackend: 'remote' })).toThrow(
			'inferenceBackend takes an object, not a string'
		);
	});

	it('sets a helper it has not seen yet', () => {
		patchSettings({
			codeHelpers: { search: true },
			codeHelperConfig: { search: { rerank: { url: 'http://box' } } }
		});
		expect(store.settings.codeHelpers).toEqual({ search: true });
		expect(store.settings.codeHelperConfig).toEqual({
			other: { keep: true },
			search: { rerank: { url: 'http://box' } }
		});
	});

	it('replaces a helper’s config whole', () => {
		patchSettings({ codeHelperConfig: { search: { rerank: { url: 'http://box' } } } });
		patchSettings({ codeHelperConfig: { search: { embed: { url: 'http://e' } } } });
		expect(store.settings.codeHelperConfig).toEqual({
			other: { keep: true },
			search: { embed: { url: 'http://e' } }
		});
	});

	it('still refuses a secret inside a helper’s config, and unknown keys elsewhere', () => {
		expect(() =>
			patchSettings({ codeHelperConfig: { search: { rerank: { apiKey: 'sk' } } } })
		).toThrow('codeHelperConfig.search.rerank.apiKey is a secret');
		expect(() => patchSettings({ codeHelperConfig: { search: [{ token: 'x' }] } })).toThrow(
			'codeHelperConfig.search[0].token is a secret'
		);
		expect(store.settings.codeHelperConfig).toEqual({ other: { keep: true } });
		expect(() => patchSettings({ codeHelperz: {} })).toThrow('no such setting: codeHelperz');
		expect(() => patchSettings({ inferenceBackend: { search: true } })).toThrow(
			'no such setting: inferenceBackend.search'
		);
	});

	it('lets null stand in for any value, and any value replace a null', () => {
		expect(mergePatch({ a: null }, { a: 'x' }, '')).toEqual({ a: 'x' });
		expect(mergePatch({ a: 'x' }, { a: null }, '')).toEqual({ a: null });
	});

	it('takes an object only', () => {
		expect(() => patchSettings('theme=dark')).toThrow('takes an object');
		expect(() => patchSettings(['theme'])).toThrow('takes an object');
	});
});

describe('which fields are secrets', () => {
	/** Every field name the settings' types declare: the store's own and the Rust structs it holds. */
	const declaredFields = (() => {
		const sources = Object.values(
			import.meta.glob<string>(['../stores/settings/*.ts', '../ipc/gen/*.ts'], {
				query: '?raw',
				import: 'default',
				eager: true
			})
		);
		const names = new Set<string>();
		for (const src of sources) {
			for (const m of src.matchAll(/(?:^|[{,;])\s*(?:readonly\s+)?"?([A-Za-z_]\w*)"?\??\s*:/gm)) {
				names.add(m[1]);
			}
		}
		return names;
	})();

	it('reads the types', () => {
		// The store's fields and the Rust structs': a glob that matched
		// nothing would pass everything below.
		expect(declaredFields.has('braveApiKey')).toBe(true);
		expect(declaredFields.has('imapHost')).toBe(true);
	});

	it('knows every field whose name looks like a secret', () => {
		const unclassified = [...declaredFields].filter(
			(n) => SECRET_LOOKING.test(n) && !SECRET_FIELDS.has(n) && !NOT_SECRETS.has(n)
		);
		// A new one: add it to SECRET_FIELDS, or to NOT_SECRETS with why.
		expect(unclassified).toEqual([]);
	});

	it('lists only fields that still exist', () => {
		const gone = [...SECRET_FIELDS, ...NOT_SECRETS].filter((n) => !declaredFields.has(n));
		expect(gone).toEqual([]);
	});

	it('still blanks a secret-looking name the types do not declare', () => {
		const { value, redacted } = redactSecrets({
			codeHelperConfig: {
				search: { api_key: 'k', clientSecret: 's', sessionCookie: 'c', passphrase: 'p', depth: 'x' }
			}
		});
		expect(value).toEqual({
			codeHelperConfig: {
				search: { api_key: '', clientSecret: '', sessionCookie: '', passphrase: '', depth: 'x' }
			}
		});
		expect(redacted).toHaveLength(4);
	});

	it("leaves a name that only looks like one, such as an ONVIF profile's token", () => {
		expect(redactSecrets({ onvif: { profileToken: 'profile_1' } }).value).toEqual({
			onvif: { profileToken: 'profile_1' }
		});
	});
});
