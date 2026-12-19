/**
 * Music model entries for tests: what Settings → Music generation keeps in
 * `musicModels`, with everything a test doesn't name left blank.
 *
 *   updateSettings({ musicModels: [musicModel('llama-toolchest', { model: 'acestep' })] });
 *
 * (Inside `vi.hoisted`, import it with `await import('#lib/testing/musicModels.ts')`.)
 */
import type { MusicCaps, MusicModelEntry } from '#lib/music/types.ts';
import { defaultMusicName } from '#lib/music/fields.ts';

type Kind = MusicModelEntry['backend'];

/** One entry on `backend`; its id is `test-<backend>` unless `fill` names one. */
export function musicModel(
	backend: Kind,
	fill: Partial<Omit<MusicModelEntry, 'backend'>> = {}
): MusicModelEntry {
	const model = fill.model ?? '';
	return {
		id: `test-${backend}`,
		name: defaultMusicName({ backend, model }),
		url: '',
		keyId: null,
		options: {},
		caps: null,
		capsAt: null,
		renamed: false,
		...fill,
		backend,
		model
	};
}

/** Caps for an ACE-Step turbo model: new songs, restyle, redo, uploads; `over` changes any. */
export function musicCaps(over: Partial<MusicCaps> = {}): MusicCaps {
	return { tasks: ['text2music', 'cover', 'repaint'], uploads: true, ...over };
}
