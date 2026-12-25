import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { SETTINGS_KEY } from '#lib/stores/settings.ts';

/**
 * Settings → Inference's remote fields from before the saved-server list
 * (`remoteServerUrls`, `remoteApiKeyId`, `remoteContextSize`,
 * `remoteVisionSupported`) move into `remoteServers` when the settings load.
 * The store is a module singleton, so each case loads a fresh instance.
 */
async function load(stored: Record<string, unknown>) {
	localStorage.setItem(SETTINGS_KEY, JSON.stringify(stored));
	vi.resetModules();
	return import('#lib/stores/settings.ts');
}

const loadInference = async (inferenceBackend: Record<string, unknown>) =>
	(await load({ inferenceBackend })).getSettings().inferenceBackend;

const facts = (contextSize: number | null, vision: boolean | null) => ({
	contextSize,
	contextSource: contextSize === null ? null : 'manual',
	vision,
	visionSource: vision === null ? null : 'manual'
});

let priorRaw: string | null;
beforeEach(() => {
	priorRaw = localStorage.getItem(SETTINGS_KEY);
});
afterEach(() => {
	if (priorRaw === null) localStorage.removeItem(SETTINGS_KEY);
	else localStorage.setItem(SETTINGS_KEY, priorRaw);
	vi.resetModules();
});

const OLD = {
	mode: 'remote',
	remoteBaseUrl: 'http://box:3000',
	remoteServerUrls: ['http://other:8080/v1', 'http://box:3000'],
	remoteApiKey: '',
	remoteApiKeyId: 'k1',
	remoteModelId: 'MiniMax-M3.1-Flash',
	remoteContextSize: 196608,
	remoteVisionSupported: false,
	remoteBackendKind: 'generic'
};

describe('moving the old remote fields into saved servers', () => {
	it("makes a server of each saved URL, and gives the active one its key and model's facts", async () => {
		const inf = await loadInference(OLD);
		expect(inf.remoteServers.map((s) => s.url)).toEqual(['http://other:8080', 'http://box:3000']);
		const box = inf.remoteServers[1];
		expect(box).toMatchObject({ name: '', apiKeyId: 'k1', hidden: false });
		expect(box.models['MiniMax-M3.1-Flash']).toMatchObject(facts(196608, false));
		expect(inf.remoteServers[0]).toMatchObject({ apiKeyId: null, models: {} });
	});

	it('removes the four fields, keeping no rollback copy', async () => {
		const inf = await loadInference(OLD);
		for (const k of [
			'remoteServerUrls',
			'remoteApiKeyId',
			'remoteContextSize',
			'remoteVisionSupported'
		]) {
			expect(inf).not.toHaveProperty(k);
		}
		expect(inf).not.toHaveProperty('legacyRemote');
	});

	it("moves each remote option's stashed profile, OpenRouter's entry hidden", async () => {
		const inf = await loadInference({
			...OLD,
			remoteProfiles: {
				openrouter: {
					remoteBaseUrl: 'https://openrouter.ai/api',
					remoteApiKey: '',
					remoteApiKeyId: 'k-or',
					remoteModelId: 'x/y',
					remoteContextSize: 128000,
					remoteVisionSupported: true,
					remoteBackendKind: 'openrouter'
				}
			}
		});
		const or = inf.remoteServers.find((s) => s.url === 'https://openrouter.ai/api');
		expect(or).toMatchObject({ apiKeyId: 'k-or', hidden: true });
		expect(or?.models['x/y']).toMatchObject(facts(128000, true));
		expect(inf.remoteProfiles.openrouter).not.toHaveProperty('remoteApiKeyId');
		expect(inf.remoteProfiles.openrouter).not.toHaveProperty('remoteContextSize');
		expect(inf.remoteProfiles.openrouter).toMatchObject({ remoteModelId: 'x/y' });
	});

	it('moves an active OpenRouter backend into its hidden entry', async () => {
		const inf = await loadInference({
			mode: 'remote',
			remoteBaseUrl: 'https://openrouter.ai/api/v1',
			remoteApiKeyId: 'k-or',
			remoteModelId: 'x/y',
			remoteContextSize: 128000,
			remoteBackendKind: 'openrouter'
		});
		expect(inf.remoteServers).toHaveLength(1);
		expect(inf.remoteServers[0]).toMatchObject({
			url: 'https://openrouter.ai/api',
			apiKeyId: 'k-or',
			hidden: true
		});
	});

	it('is a no-op the second time', async () => {
		const first = await loadInference(OLD);
		const again = await loadInference(first as unknown as Record<string, unknown>);
		expect(again).toEqual(first);
	});

	it('keeps a size saved by hand over an old one, and fills what was missing', async () => {
		const inf = await loadInference({
			...OLD,
			remoteServers: [
				{
					url: 'http://box:3000',
					name: 'Box',
					apiKeyId: 'k-new',
					hidden: false,
					models: {
						'MiniMax-M3.1-Flash': {
							contextSize: 65536,
							contextSource: 'manual',
							vision: null,
							visionSource: null,
							updatedAt: 5
						}
					}
				}
			]
		});
		const box = inf.remoteServers.find((s) => s.url === 'http://box:3000');
		expect(box).toMatchObject({ name: 'Box', apiKeyId: 'k-new' });
		expect(box?.models['MiniMax-M3.1-Flash']).toMatchObject(facts(65536, false));
		expect(inf.remoteServers.map((s) => s.url)).toEqual(['http://box:3000', 'http://other:8080']);
	});

	it('drops the rollback copy an earlier build kept', async () => {
		const first = await loadInference(OLD);
		const inf = await loadInference({
			...first,
			legacyRemote: { remoteServerUrls: [], remoteApiKeyId: 'k1', remoteProfiles: {} }
		});
		expect(inf).not.toHaveProperty('legacyRemote');
		expect(inf.remoteServers).toEqual(first.remoteServers);
	});

	it('saves the active server even with no old list, and leaves a blank config alone', async () => {
		expect(
			(await loadInference({ mode: 'remote', remoteBaseUrl: 'http://host:8080' })).remoteServers
		).toMatchObject([{ url: 'http://host:8080' }]);
		const blank = await loadInference({ mode: 'local', remoteBaseUrl: '' });
		expect(blank.remoteServers).toEqual([]);
		expect(blank).not.toHaveProperty('legacyRemote');
	});

	it('wires a legacy inline key to the active server through a Migrated key', async () => {
		const s = await load({
			inferenceBackend: { mode: 'remote', remoteBaseUrl: 'http://box:3000', remoteApiKey: 'sk-x' }
		});
		const keys = s.getSettings().apiKeys;
		expect(keys).toHaveLength(1);
		expect(keys[0]).toMatchObject({ name: 'Migrated', value: 'sk-x' });
		expect(s.getSettings().inferenceBackend.remoteServers[0].apiKeyId).toBe(keys[0].id);
		// Loading what that made doesn't make a second one.
		const again = await load(
			structuredClone(s.getSettings()) as unknown as Record<string, unknown>
		);
		expect(again.getSettings().apiKeys).toHaveLength(1);
	});

	it('moves old fields a later write puts back (the Remote control API, a script)', async () => {
		const s = await load({});
		s.updateInferenceBackend({
			mode: 'remote',
			remoteBaseUrl: 'http://box:3000',
			remoteModelId: 'm',
			remoteContextSize: 4096
		} as unknown as Parameters<typeof s.updateInferenceBackend>[0]);
		const inf = s.getSettings().inferenceBackend;
		expect(inf).not.toHaveProperty('remoteContextSize');
		expect(inf.remoteServers[0].models.m).toMatchObject(facts(4096, null));
	});
});

describe('the speech model', () => {
	it('is Nano for the old default, and whisper for whoever chose large-v3-turbo', async () => {
		const read = async (stored: Record<string, unknown>) => {
			const { speechModel, speechLanguage } = (await load(stored)).getSettings();
			return [speechModel, speechLanguage];
		};
		expect(await read({ speechModel: 'base.en' })).toEqual(['nano', 'en']);
		expect(await read({ theme: 'dark' })).toEqual(['nano', 'en']);
		expect(await read({ speechModel: 'large-v3-turbo', speechLanguage: 'auto' })).toEqual([
			'large-v3-turbo',
			'auto'
		]);
		expect(await read({ speechModel: 'nano', speechLanguage: 'tlh' })).toEqual(['nano', 'en']);
	});
});
