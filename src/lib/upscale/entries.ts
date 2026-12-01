/**
 * The upscalers Settings → Image generation and Settings → Video generation keep
 * (`imageUpscalers`, `videoUpscalers`), in the order the upscale tools try
 * them: the list, and editing it. As `#lib/videogen/entries.ts` does for
 * video models.
 */

import {
	createGenerationEntryStore,
	type GenerationEntryStore
} from '#lib/generation/entryStore.ts';
import { getSettings, updateSettings } from '#lib/stores/settings.ts';
import type { UpscalerCaps, UpscalerEntry, UpscalerKind } from '#lib/upscale/types.ts';
import type { VideoModelEntry } from '#lib/videogen/types.ts';

const FIELD = { image: 'imageUpscalers', video: 'videoUpscalers' } as const;

/** Where each list is set, for messages. */
export const UPSCALERS_SECTION: Record<UpscalerKind, string> = {
	image: 'Settings → Image generation → Upscalers',
	video: 'Settings → Video generation → Upscalers'
};

/** A new entry's name: its instance, or "Upscaler" before one is picked. */
export function defaultUpscalerName(e: Pick<UpscalerEntry, 'model'>): string {
	return e.model.trim() || 'Upscaler';
}

function makeStore(kind: UpscalerKind): GenerationEntryStore<'llama-toolchest', UpscalerCaps> {
	return createGenerationEntryStore<'llama-toolchest', UpscalerCaps>({
		read: () => getSettings()[FIELD[kind]],
		write: (list) => updateSettings({ [FIELD[kind]]: list }),
		defaultName: defaultUpscalerName
	});
}

const stores: Record<UpscalerKind, GenerationEntryStore<'llama-toolchest', UpscalerCaps>> = {
	image: makeStore('image'),
	video: makeStore('video')
};

/** Every upscaler of `kind` Settings keeps, turned off or not: for Settings and editing the list. */
export const allUpscalerEntries = (kind: UpscalerKind): UpscalerEntry[] => stores[kind].all();

/** The upscalers of `kind` that are turned on, in the order they are tried. */
export const upscalerEntries = (kind: UpscalerKind): UpscalerEntry[] => stores[kind].enabled();

/** The upscaler with this id, turned off or not. */
export const upscalerById = (kind: UpscalerKind, id: string): UpscalerEntry | undefined =>
	stores[kind].byId(id);

export const upscalerByName = (kind: UpscalerKind, name: string): UpscalerEntry | undefined =>
	stores[kind].byName(name);

/** A new upscaler at the end of the list, with `fill`; its id. */
export function addUpscaler(
	kind: UpscalerKind,
	fill: Partial<Pick<UpscalerEntry, 'url' | 'keyId' | 'model' | 'caps'>> = {}
): string {
	return stores[kind].add('llama-toolchest', fill);
}

/**
 * Change upscaler `id`. A new address, key or instance forgets what a probe
 * saw; a new instance renames it, unless the user named it.
 */
export function updateUpscaler(
	kind: UpscalerKind,
	id: string,
	patch: Partial<Omit<UpscalerEntry, 'id'>>
): void {
	stores[kind].update(id, patch);
}

/** Name upscaler `id`; an empty name gives it back its instance's. */
export function renameUpscaler(kind: UpscalerKind, id: string, name: string): void {
	stores[kind].rename(id, name);
}

/** Move upscaler `id` up (-1) or down (+1) the list. */
export function moveUpscaler(kind: UpscalerKind, id: string, delta: -1 | 1): void {
	stores[kind].move(id, delta);
}

export function removeUpscaler(kind: UpscalerKind, id: string): void {
	stores[kind].remove(id);
}

/** Turn upscaler `id` on or off, keeping it and its place in the list. */
export function setUpscalerEnabled(kind: UpscalerKind, id: string, on: boolean): void {
	stores[kind].setEnabled(id, on);
}

/** Remember what a probe of upscaler `id` said. Nothing is written when it is unchanged. */
export function saveUpscalerCaps(kind: UpscalerKind, id: string, caps: UpscalerCaps): void {
	stores[kind].saveCaps(id, caps);
}

/**
 * A video upscaler as a video model entry, so the toolchest video backend
 * (which sends and follows upscale jobs) can be built from it.
 */
export function upscalerAsVideoEntry(e: UpscalerEntry): VideoModelEntry {
	return {
		id: e.id,
		name: e.name,
		backend: 'llama-toolchest',
		url: e.url,
		keyId: e.keyId,
		model: e.model,
		options: {},
		caps: null,
		capsAt: null,
		renamed: e.renamed
	};
}
