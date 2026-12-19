/**
 * Fill in what each music model can do where no probe has said yet, so the
 * tools can route without asking every server first. A model that doesn't
 * answer stays unknown and is asked again when a song needs it.
 */

import { musicBackendForEntry } from '#lib/music/index.ts';
import { musicEntries, saveMusicCaps } from '#lib/music/entries.ts';

export async function refreshMissingMusicCaps(): Promise<void> {
	for (const entry of musicEntries()) {
		if (entry.caps) continue;
		const backend = musicBackendForEntry(entry);
		if (!backend) continue;
		try {
			if (!(await backend.probe()).ok) continue;
			saveMusicCaps(entry.id, await backend.capabilities());
		} catch (e) {
			console.warn(`could not probe music model ${entry.name}`, e);
		}
	}
}
