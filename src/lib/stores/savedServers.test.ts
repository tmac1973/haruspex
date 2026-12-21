import { describe, expect, it } from 'vitest';
import {
	findServer,
	lastUsedModel,
	listServers,
	modelFacts,
	serverKey,
	serverKeyId,
	serverLabel,
	withFacts,
	withListedModels,
	withoutModel,
	withoutServer,
	withServer,
	withServerKey,
	withServerName,
	type FactsHow
} from './savedServers';
import type { SavedServer } from './settings';

type Cfg = { remoteServers: SavedServer[] };
const empty: Cfg = { remoteServers: [] };
const BOX = 'http://box:3000';
const M = 'MiniMax-M3.1-Flash';

describe('serverKey', () => {
	it.each([
		['http://box:3000', 'http://box:3000'],
		['http://box:3000/', 'http://box:3000'],
		['http://box:3000/v1', 'http://box:3000'],
		['http://box:3000/v1/', 'http://box:3000'],
		['  HTTP://Box:3000/v1  ', 'http://box:3000'],
		['https://api.minimax.io/v1', 'https://api.minimax.io'],
		['https://openrouter.ai/api/v1', 'https://openrouter.ai/api'],
		['http://box:3000/proxy/V1', 'http://box:3000/proxy/V1'],
		['', '']
	])('%s → %s', (url, key) => {
		expect(serverKey(url)).toBe(key);
	});

	it('finds one entry under every spelling', () => {
		const cfg = withServerKey(empty, 'http://box:3000/v1/', 'k1');
		expect(cfg.remoteServers).toHaveLength(1);
		expect(serverKeyId(cfg, 'HTTP://BOX:3000')).toBe('k1');
		expect(withServer(cfg, BOX)).toBe(cfg);
	});
});

describe('withFacts', () => {
	const sized = (size: number, how: FactsHow) =>
		withFacts(empty, BOX, M, { contextSize: size, vision: true }, how);

	it.each<[FactsHow, FactsHow, number]>([
		['auto-probe', 'auto-probe', 2],
		['auto-probe', 'pressed-probe', 2],
		['auto-probe', 'manual', 2],
		['pressed-probe', 'auto-probe', 2],
		['pressed-probe', 'pressed-probe', 2],
		['pressed-probe', 'manual', 2],
		['manual', 'auto-probe', 1],
		['manual', 'pressed-probe', 2],
		['manual', 'manual', 2]
	])('a size saved by %s, then one from %s: %i wins', (first, second, winner) => {
		const cfg = withFacts(sized(1000, first), BOX, M, { contextSize: 2000 }, second);
		expect(modelFacts(cfg, BOX, M)?.contextSize).toBe(winner * 1000);
	});

	it('marks what a probe learned as probed and what was typed as manual', () => {
		expect(modelFacts(sized(1000, 'auto-probe'), BOX, M)).toMatchObject({
			contextSource: 'probe',
			visionSource: 'probe'
		});
		expect(modelFacts(sized(1000, 'pressed-probe'), BOX, M)?.contextSource).toBe('probe');
		expect(modelFacts(sized(1000, 'manual'), BOX, M)?.contextSource).toBe('manual');
	});

	it('saves a model used for the first time even when nothing is known about it', () => {
		const cfg = withFacts(
			{ remoteServers: [{ url: BOX, name: '', apiKeyId: null, hidden: false, models: {} }] },
			BOX,
			M,
			{ contextSize: null, vision: null },
			'pressed-probe'
		);
		expect(modelFacts(cfg, BOX, M)).toMatchObject({ contextSize: null, vision: null });
	});

	it('never lets a probe that learned nothing clear a value', () => {
		for (const how of ['auto-probe', 'pressed-probe'] as const) {
			const cfg = withFacts(
				sized(1000, 'manual'),
				BOX,
				M,
				{ contextSize: null, vision: null },
				how
			);
			expect(modelFacts(cfg, BOX, M)).toMatchObject({ contextSize: 1000, vision: true });
		}
	});

	it('lets the user clear a value', () => {
		const cfg = withFacts(sized(1000, 'manual'), BOX, M, { contextSize: null }, 'manual');
		expect(modelFacts(cfg, BOX, M)).toMatchObject({
			contextSize: null,
			contextSource: null,
			vision: true
		});
	});

	it('protects vision set by hand from an automatic probe on its own', () => {
		let cfg = withFacts(empty, BOX, M, { vision: false }, 'manual');
		cfg = withFacts(cfg, BOX, M, { contextSize: 4096, vision: true }, 'auto-probe');
		expect(modelFacts(cfg, BOX, M)).toMatchObject({ contextSize: 4096, vision: false });
	});

	it('changes nothing, not even the object, when nothing differs', () => {
		const cfg = sized(1000, 'manual');
		expect(withFacts(cfg, BOX, M, { contextSize: 1000 }, 'manual')).toBe(cfg);
		expect(withFacts(cfg, BOX, M, {}, 'manual')).toBe(cfg);
		expect(withFacts(cfg, BOX, '', { contextSize: 5 }, 'manual')).toBe(cfg);
	});

	it('saves the server when it is new', () => {
		expect(findServer(sized(1000, 'manual'), BOX)).toMatchObject({
			url: BOX,
			name: '',
			apiKeyId: null,
			hidden: false
		});
	});
});

describe('the server list', () => {
	const two = withServerKey(withServer(empty, 'https://openrouter.ai/api/v1'), BOX, 'k1');

	it("hides OpenRouter's entry unless asked", () => {
		expect(listServers(two).map((s) => s.url)).toEqual([BOX]);
		expect(listServers(two, { includeHidden: true })).toHaveLength(2);
		expect(findServer(two, 'https://openrouter.ai/api')?.hidden).toBe(true);
	});

	it('renames, labelling an unnamed server by its host', () => {
		expect(serverLabel(findServer(two, BOX)!)).toBe('box:3000');
		const named = withServerName(two, BOX, '  Box  ');
		expect(serverLabel(findServer(named, BOX)!)).toBe('Box');
	});

	it('forgets one model, and removes a server with everything saved for it', () => {
		let cfg = withFacts(two, BOX, M, { contextSize: 4096 }, 'manual');
		cfg = withFacts(cfg, BOX, 'other', { contextSize: 8192 }, 'manual');
		cfg = withoutModel(cfg, BOX, M);
		expect(modelFacts(cfg, BOX, M)).toBeNull();
		expect(modelFacts(cfg, BOX, 'other')?.contextSize).toBe(8192);
		expect(withoutModel(cfg, BOX, M)).toBe(cfg);
		cfg = withoutServer(cfg, `${BOX}/v1`);
		expect(findServer(cfg, BOX)).toBeUndefined();
		expect(listServers(cfg, { includeHidden: true })).toHaveLength(1);
	});
});

describe('lastUsedModel', () => {
	const facts = (updatedAt: number) => ({
		contextSize: null,
		contextSource: null,
		vision: null,
		visionSource: null,
		updatedAt
	});

	it('picks the model whose facts changed last', () => {
		const s: SavedServer = {
			url: BOX,
			name: '',
			apiKeyId: null,
			hidden: false,
			models: { a: facts(3), b: facts(9), c: facts(1) }
		};
		expect(lastUsedModel(s)).toBe('b');
	});

	it('is null for a server with no saved models', () => {
		expect(lastUsedModel({ url: BOX, name: '', apiKeyId: null, hidden: false, models: {} })).toBe(
			null
		);
	});
});

describe('withListedModels', () => {
	const caps = {
		supported: true,
		default_enabled: true,
		toggle: 'effort',
		kwarg: null,
		effort_levels: ['low', 'medium', 'max'],
		default_effort: 'high'
	};

	it('brings every saved model the probe lists up to date, and saves no other', () => {
		let cfg = withFacts(empty, BOX, 'opus', {}, 'manual');
		cfg = withFacts(cfg, BOX, 'fable', { contextSize: 4096 }, 'manual');
		cfg = withListedModels(cfg, BOX, [
			{ id: 'opus', facts: { contextSize: 1_000_000, reasoningCaps: caps } },
			{ id: 'fable', facts: { contextSize: 1_000_000, reasoningCaps: caps } },
			{ id: 'haiku', facts: { reasoningCaps: caps } }
		]);
		const opus = modelFacts(cfg, BOX, 'opus');
		expect(opus?.reasoningCaps?.effort_levels).toEqual(caps.effort_levels);
		expect(opus?.contextSize).toBe(1_000_000);
		// What the user typed stays, as for any automatic probe.
		expect(modelFacts(cfg, BOX, 'fable')?.contextSize).toBe(4096);
		expect(modelFacts(cfg, BOX, 'fable')?.reasoningCaps).toEqual(caps);
		expect(modelFacts(cfg, BOX, 'haiku')).toBeNull();
	});

	it('leaves an unsaved server alone', () => {
		expect(withListedModels(empty, BOX, [{ id: 'opus', facts: { reasoningCaps: caps } }])).toBe(
			empty
		);
	});
});
