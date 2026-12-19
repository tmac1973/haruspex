/**
 * The music models Settings → Music generation keeps (`musicModels`), each
 * one model on one server, in the order the music tools try them: the list,
 * and editing it; the one a job was sent for. A backend is built from an
 * entry (`#lib/music/registry.ts`).
 */

import { createGenerationEntryStore } from '#lib/generation/entryStore.ts';
import { getSettings, updateSettings } from '#lib/stores/settings.ts';
import { defaultMusicName } from '#lib/music/fields.ts';
import type {
	MusicBackendKind,
	MusicCaps,
	MusicJobHandle,
	MusicModelEntry
} from '#lib/music/types.ts';

export { MUSIC_BACKEND_LABEL, defaultMusicName, musicServedBy } from '#lib/music/fields.ts';

const store = createGenerationEntryStore<MusicBackendKind, MusicCaps>({
	read: () => getSettings().musicModels,
	write: (musicModels) => updateSettings({ musicModels }),
	defaultName: defaultMusicName
});

/** Every music model Settings keeps, turned off or not: for Settings and editing the list. */
export const allMusicEntries = (): MusicModelEntry[] => store.all();

/** The music models that are turned on, in the order they are tried. */
export const musicEntries = (): MusicModelEntry[] => store.enabled();

/** Whether any music model is on: what offers the music tools. */
export const musicOn = (): boolean => musicEntries().length > 0;

/** The first music model, or null when there is none. */
export const firstMusicEntry = (): MusicModelEntry | null => store.first();

/** The music model with this id, turned off or not, or undefined. */
export const musicEntryById = (id: string): MusicModelEntry | undefined => store.byId(id);

/** The music model with this name, or undefined. */
export const musicEntryByName = (name: string): MusicModelEntry | undefined => store.byName(name);

/** A new entry for `backend` at the end of the list, with `fill`; its id. */
export function addMusicModel(
	backend: MusicBackendKind,
	fill: Partial<Pick<MusicModelEntry, 'url' | 'keyId'>> = {}
): string {
	return store.add(backend, fill);
}

/**
 * Change entry `id`. A change to its backend, address, key or model forgets
 * what a probe saw; a new model or backend renames it, unless the user named it.
 */
export function updateMusicModel(id: string, patch: Partial<Omit<MusicModelEntry, 'id'>>): void {
	store.update(id, patch);
}

/** Name entry `id`; an empty name gives it back its model's. */
export function renameMusicModel(id: string, name: string): void {
	store.rename(id, name);
}

/** Move entry `id` up (-1) or down (+1) the list. */
export function moveMusicModel(id: string, delta: -1 | 1): void {
	store.move(id, delta);
}

export function removeMusicModel(id: string): void {
	store.remove(id);
}

/** Turn entry `id` on or off, keeping it and its place in the list. */
export function setMusicModelEnabled(id: string, on: boolean): void {
	store.setEnabled(id, on);
}

/** Remember what a probe of entry `id` said it can do; nothing is written when it is the same. */
export function saveMusicCaps(id: string, caps: MusicCaps): void {
	store.saveCaps(id, caps);
}

/**
 * The entry a job `handle` was sent for, for `resume`: the saved one with its
 * id and backend, else one made from the handle alone (a model since removed
 * or changed, or a handle from before the list). Either way `resume` asks the
 * server and key the handle names.
 */
export function musicEntryForHandle(handle: MusicJobHandle): MusicModelEntry {
	const saved = allMusicEntries().find(
		(e) => e.id === handle.entryId && e.backend === handle.backend
	);
	if (saved) return saved;
	return store.blank(handle.backend, {
		id: handle.entryId || handle.backend,
		url: handle.baseUrl,
		keyId: handle.extra?.keyId || null,
		model: handle.model
	});
}
