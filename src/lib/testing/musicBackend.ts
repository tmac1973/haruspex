/**
 * A music backend for tool tests: `#lib/music/index.ts` with every entry's
 * backend replaced by one that answers its probe, says it can do what
 * `caps()` says, and makes songs with the test's own mocks.
 *
 *   vi.mock('#lib/music/index.ts', async (importOriginal) =>
 *     (await import('#lib/testing/musicBackend.ts')).mockMusicIndex(importOriginal, () => ({
 *       caps: state.caps, generate: state.generate, resume: state.resume
 *     }))
 *   );
 */
import type { MusicBackend } from '#lib/music/backend.ts';
import type { MusicCaps, MusicModelEntry } from '#lib/music/types.ts';

export interface FakeMusic {
	caps?: MusicCaps;
	generate?: MusicBackend['generate'];
	resume?: MusicBackend['resume'];
}

const ALL: MusicCaps = {
	tasks: ['text2music', 'cover', 'repaint', 'lego', 'extract', 'complete'],
	uploads: true
};

export async function mockMusicIndex(
	importOriginal: <T>() => Promise<T>,
	fake: (entry: MusicModelEntry) => FakeMusic
) {
	const original = await importOriginal<typeof import('#lib/music/index.ts')>();
	return {
		...original,
		musicBackendForEntry: (entry: MusicModelEntry): MusicBackend => {
			const f = fake(entry);
			return {
				kind: entry.backend,
				probe: async () => ({ ok: true, detail: 'Connected.' }),
				capabilities: async () => f.caps ?? ALL,
				generate: (...a) => f.generate!(...a),
				resume: (...a) => f.resume!(...a)
			};
		}
	};
}
