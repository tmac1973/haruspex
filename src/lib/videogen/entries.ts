/**
 * The video models Settings → Video generation keeps (`videoModels`), each one
 * model on one server, in the order `generate_video` tries them: the list, and
 * editing it; the one a job was sent for; the key a call to one sends. A
 * backend is built from an entry (`#lib/videogen/registry.ts`).
 */

import { createGenerationEntryStore } from '#lib/generation/entryStore.ts';
import { getSettings, updateSettings } from '#lib/stores/settings.ts';
import { toolchestKeyFor } from '#lib/toolchest/models.ts';
import { defaultVideoName } from '#lib/videogen/fields.ts';
import type {
	VideoBackendKind,
	VideoCaps,
	VideoJobHandle,
	VideoModelEntry
} from '#lib/videogen/types.ts';

export { VIDEO_BACKEND_LABEL, defaultVideoName } from '#lib/videogen/fields.ts';

const store = createGenerationEntryStore<VideoBackendKind, VideoCaps>({
	read: () => getSettings().videoModels,
	write: (videoModels) => updateSettings({ videoModels }),
	defaultName: defaultVideoName
});

/** Every video model Settings keeps, turned off or not: for Settings and editing the list. */
export const allVideoEntries = (): VideoModelEntry[] => store.all();

/** The video models that are turned on, in the order they are tried. */
export const videoEntries = (): VideoModelEntry[] => store.enabled();

/** The first video model, or null when there is none. */
export const firstVideoEntry = (): VideoModelEntry | null => store.first();

/** The video models' names, in order: what the tool's `model` may be. */
export const videoEntryNames = (): string[] => store.names();

/** The video model with this id, turned off or not, or undefined. */
export const videoEntryById = (id: string): VideoModelEntry | undefined => store.byId(id);

/** The video model with this name, or undefined. */
export const videoEntryByName = (name: string): VideoModelEntry | undefined => store.byName(name);

/** A new entry for `backend` at the end of the list, with `fill`; its id. */
export function addVideoModel(
	backend: VideoBackendKind,
	fill: Partial<Pick<VideoModelEntry, 'url' | 'keyId'>> = {}
): string {
	return store.add(backend, fill);
}

/**
 * Change entry `id`. A change to its backend, address, key, model or options
 * forgets what a probe saw; a new model or backend renames it, unless the
 * user named it.
 */
export function updateVideoModel(id: string, patch: Partial<Omit<VideoModelEntry, 'id'>>): void {
	store.update(id, patch);
}

/** Name entry `id`; an empty name gives it back its model's. */
export function renameVideoModel(id: string, name: string): void {
	store.rename(id, name);
}

/** Move entry `id` up (-1) or down (+1) the list. */
export function moveVideoModel(id: string, delta: -1 | 1): void {
	store.move(id, delta);
}

export function removeVideoModel(id: string): void {
	store.remove(id);
}

/** Turn entry `id` on or off, keeping it and its place in the list. */
export function setVideoModelEnabled(id: string, on: boolean): void {
	store.setEnabled(id, on);
}

/**
 * Remember what a probe of entry `id` said it can do. Nothing is written when
 * it is what was already kept.
 */
export function saveVideoCaps(id: string, caps: VideoCaps): void {
	store.saveCaps(id, caps);
}

/** The key a call for `e` sends: its named key's value, or none. */
export function videoEntryApiKey(e: Pick<VideoModelEntry, 'keyId'>): Promise<string> {
	return toolchestKeyFor(e.keyId);
}

/**
 * The entry a job `handle` was sent for, for `resume`: the saved one with its
 * id and backend, else one made from the handle alone (a model since removed
 * or changed, or a handle from before the list, which names none). Either way
 * `resume` asks the server, backend and key the handle names.
 */
export function videoEntryForHandle(handle: VideoJobHandle): VideoModelEntry {
	const saved = allVideoEntries().find(
		(e) => e.id === handle.entryId && e.backend === handle.backend
	);
	if (saved) return saved;
	return store.blank(handle.backend, {
		id: handle.entryId || handle.backend,
		url: handle.baseUrl,
		keyId: handle.keyId || null,
		model: handle.model,
		options: { ...(handle.extra ?? {}) }
	});
}
