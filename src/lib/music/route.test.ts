import { describe, it, expect, vi, beforeEach } from 'vitest';
import type { MusicCaps, MusicModelEntry } from '#lib/music/types.ts';

const state = vi.hoisted(() => ({
	models: [] as MusicModelEntry[],
	/** What each entry's server says, by id: its caps, or that it is away. */
	answers: {} as Record<string, MusicCaps | 'away'>,
	asked: [] as string[]
}));

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore({})
);
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		overDefaults: true,
		settings: () => ({ musicModels: state.models })
	})
);
vi.mock('#lib/music/index.ts', async (importOriginal) => {
	const original = await importOriginal<typeof import('#lib/music/index.ts')>();
	return {
		...original,
		musicBackendForEntry: (entry: MusicModelEntry) => ({
			kind: entry.backend,
			probe: async () => {
				state.asked.push(entry.id);
				return state.answers[entry.id] === 'away'
					? { ok: false, detail: 'Could not reach the server.' }
					: { ok: true, detail: 'Connected.' };
			},
			capabilities: async () => state.answers[entry.id] as MusicCaps,
			generate: vi.fn(),
			resume: vi.fn()
		})
	};
});

import { fitLength, needOf, refusalFor, routeMusic, NOT_SET_UP } from './route';
import { musicCaps, musicModel } from '#lib/testing/musicModels.ts';

const ACE_MUSIC = musicCaps({ tasks: ['text2music', 'cover'], uploads: false });
const BASE = musicCaps({
	tasks: ['text2music', 'cover', 'repaint', 'lego', 'extract', 'complete']
});

function model(id: string, caps: MusicCaps | null = null, disabled = false): MusicModelEntry {
	return musicModel('llama-toolchest', { id, name: id, model: id, caps, disabled });
}

beforeEach(() => {
	state.models = [];
	state.answers = {};
	state.asked = [];
});

describe('needOf', () => {
	it('needs uploads when a source or a style reference goes with it', () => {
		expect(needOf({})).toEqual({ task: 'text2music', uploads: false });
		expect(needOf({ reference: { name: 'a.mp3', bytes: new Uint8Array() } } as never)).toEqual({
			task: 'text2music',
			uploads: true
		});
		expect(needOf({ task: 'lego', source: {} } as never)).toEqual({ task: 'lego', uploads: true });
	});
});

describe('routeMusic', () => {
	it('says music is not set up with no models', async () => {
		await expect(routeMusic({ task: 'text2music', uploads: false })).rejects.toThrow(NOT_SET_UP);
	});

	it('takes the first model in order that can, skipping one known to be unable', async () => {
		state.models = [model('acemusic', ACE_MUSIC), model('xl-base', BASE)];
		state.answers = { acemusic: ACE_MUSIC, 'xl-base': BASE };
		const plain = await routeMusic({ task: 'text2music', uploads: false });
		expect(plain.entry.id).toBe('acemusic');
		state.asked = [];
		const repaint = await routeMusic({ task: 'repaint', uploads: true });
		expect(repaint.entry.id).toBe('xl-base');
		expect(state.asked).toEqual(['xl-base']);
	});

	it('prefers a model that makes a song that long, and takes a shorter one when none does', async () => {
		const long = musicCaps({ tasks: ['text2music'], uploads: false, maxSeconds: 600 });
		state.models = [model('turbo', musicCaps()), model('acemusic', long)];
		state.answers = { turbo: musicCaps(), acemusic: long };
		const fits = await routeMusic(needOf({ durationSec: 400 }));
		expect(fits.entry.id).toBe('acemusic');
		const short = await routeMusic({ task: 'cover', uploads: true, seconds: 400 });
		expect(short.entry.id).toBe('turbo');
		const req = { durationSec: 400 };
		expect(fitLength(req, short)).toBe('Length set to 240 s, the longest turbo makes.');
		expect(req.durationSec).toBe(240);
		expect(fitLength({ durationSec: 400 }, fits)).toBeNull();
	});

	it('passes over a model that is away and skips one switched off', async () => {
		state.models = [model('off', BASE, true), model('away'), model('xl-base')];
		state.answers = { away: 'away', 'xl-base': BASE };
		const routed = await routeMusic({ task: 'lego', uploads: true });
		expect(routed.entry.id).toBe('xl-base');
		expect(state.asked).toEqual(['away', 'xl-base']);
	});

	it('says what no model can do when every one answered', async () => {
		state.models = [model('acemusic', ACE_MUSIC), model('turbo', musicCaps())];
		await expect(routeMusic({ task: 'lego', uploads: true })).rejects.toThrow(
			'None of the music models in Settings → Music generation can add an instrument. It needs a base model, such as ACE-Step 1.5 XL base.'
		);
	});

	it('sends a score cover only to a model that takes a score', async () => {
		const scores = { ...ACE_MUSIC, score: true };
		state.models = [model('xl-base', BASE), model('acemusic', scores)];
		state.answers = { 'xl-base': BASE, acemusic: scores };
		const need = needOf({ task: 'cover', score: 'X:1', durationSec: 120 });
		expect(need).toEqual({ task: 'cover', uploads: false, seconds: 120, score: true });
		expect((await routeMusic(need)).entry.id).toBe('acemusic');
		state.models = [model('xl-base', BASE)];
		await expect(routeMusic(need)).rejects.toThrow(
			'None of the music models in Settings → Music generation can follow a score.'
		);
	});

	it('names the models when a named one is not in the list', async () => {
		state.models = [model('acemusic', ACE_MUSIC), model('xl-base', BASE)];
		await expect(
			routeMusic({ task: 'text2music', uploads: false }, { named: 'nope' })
		).rejects.toThrow('There is no music model called nope. The models are: acemusic, xl-base.');
	});

	it('refuses a named model that cannot, naming one that can', async () => {
		state.models = [model('acemusic', ACE_MUSIC), model('xl-base', BASE)];
		state.answers = { acemusic: ACE_MUSIC, 'xl-base': BASE };
		await expect(
			routeMusic({ task: 'cover', uploads: true }, { named: 'acemusic' })
		).rejects.toThrow("acemusic can't take a song to work from. xl-base can.");
	});
});

describe('refusalFor', () => {
	it('is null when one model can, or one could not be asked', async () => {
		state.models = [model('acemusic', ACE_MUSIC), model('xl-base', BASE)];
		expect(await refusalFor({ task: 'repaint', uploads: true })).toBeNull();
		state.models = [model('acemusic', ACE_MUSIC), model('away')];
		state.answers = { away: 'away' };
		expect(await refusalFor({ task: 'repaint', uploads: true })).toBeNull();
	});

	it('probes a model no probe has answered for before refusing', async () => {
		state.models = [model('acemusic')];
		state.answers = { acemusic: ACE_MUSIC };
		expect(await refusalFor({ task: 'text2music', uploads: true })).toBe(
			'None of the music models in Settings → Music generation can take a song to work from.'
		);
		expect(state.asked).toEqual(['acemusic']);
	});
});
