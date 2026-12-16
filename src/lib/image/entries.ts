/**
 * The image models Settings → Image generation keeps (`imageModels`), each one model on
 * one server, in the order the image tools try them: the list, and editing
 * it; the one a job was sent for; the key a call to one sends. A backend is
 * built from an entry (`#lib/image/registry.ts`).
 */

import { upscalerEntries } from '#lib/upscale/entries.ts';
import { getSettings, updateSettings } from '#lib/stores/settings.ts';
import type { ImageBackendCapabilities, ImageModelEntry } from '#lib/image/types.ts';
import type { ImageJobHandle } from '#lib/image/backend.ts';
import { toolchestKeyFor } from '#lib/toolchest/models.ts';
import { createGenerationEntryStore } from '#lib/generation/entryStore.ts';
import { imageKeysReady } from '#lib/image/keys.ts';
import { defaultImageName } from '#lib/image/fields.ts';

export { IMAGE_BACKEND_LABEL, defaultImageName } from '#lib/image/fields.ts';

type EntryKind = ImageModelEntry['backend'];

const store = createGenerationEntryStore<EntryKind, ImageBackendCapabilities>({
	read: () => getSettings().imageModels,
	write: (imageModels) => updateSettings({ imageModels }),
	defaultName: defaultImageName
});

/** Every image model Settings keeps, turned off or not: for Settings and editing the list. */
export const allImageEntries = (): ImageModelEntry[] => store.all();

/** The image models that are turned on, in the order they are tried. */
export const imageEntries = (): ImageModelEntry[] => store.enabled();

/** The first image model, or null when there is none. */
export const firstImageEntry = (): ImageModelEntry | null => store.first();

/** The image models' names, in order: what the tools' `model` may be. */
export const imageEntryNames = (): string[] => store.names();

/**
 * The names of the models that can do `op`, or may (no probe has said), in
 * Settings order: what a tool offers as its `model` argument, so a model a
 * probe found can't edit isn't offered for edits. Every model draws.
 */
export function imageEntryNamesFor(op: 'draw' | 'edit' | 'upscale'): string[] {
	const models = imageEntries()
		.filter((e) => (op === 'upscale' ? modelUpscales(e) : op === 'draw' || !e.caps || !!e.caps[op]))
		.map((e) => e.name);
	return op === 'upscale' ? [...upscalerEntries('image').map((e) => e.name), ...models] : models;
}

/**
 * An image model that upscales with its own server's upscaler, or may (no
 * probe has said): the bundled engine, ComfyUI and Lemonade. A toolchest
 * server's upscalers are entries of their own in Settings → Image generation → Upscalers,
 * and OpenRouter has none.
 */
export function modelUpscales(e: ImageModelEntry): boolean {
	if (e.backend === 'llama-toolchest' || e.backend === 'openrouter') return false;
	return !e.caps || !!e.caps.upscale;
}

/** The pictures one edit took before models said: what an unprobed one is assumed to take. */
export const UNPROBED_EDIT_PICTURES = 4;

/**
 * The most pictures one edit can combine on any image model; 0 when none can
 * edit. A model no probe has answered for counts as taking
 * `UNPROBED_EDIT_PICTURES`, so a list nobody has probed still offers editing.
 */
export function maxEditPictures(): number {
	const each = imageEntries().map((e) =>
		!e.caps ? UNPROBED_EDIT_PICTURES : e.caps.edit ? (e.caps.maxEditImages ?? 1) : 0
	);
	return Math.max(0, ...each);
}

/**
 * Some image model can `op`, or may: one no probe has answered for counts.
 * For an upscale, so does an upscaler in the list.
 */
export function anyImageEntryCan(op: 'edit' | 'upscale'): boolean {
	if (op === 'upscale') {
		return upscalerEntries('image').length > 0 || imageEntries().some(modelUpscales);
	}
	return imageEntries().some((e) => !e.caps || !!e.caps[op]);
}

/** The image model with this id, turned off or not, or undefined. */
export const imageEntryById = (id: string): ImageModelEntry | undefined => store.byId(id);

/**
 * The first image model on a `kind` backend, or a blank one when there is
 * none: for the one-backend-per-kind exports (`legacyBackend`) and the
 * toolchest views that default to one.
 */
export function imageEntryOfKind(kind: EntryKind): ImageModelEntry {
	return imageEntries().find((e) => e.backend === kind) ?? store.blank(kind);
}

/** A new entry for `backend` at the end of the list, with `fill`; its id. */
export function addImageModel(
	backend: EntryKind,
	fill: Partial<Pick<ImageModelEntry, 'url' | 'keyId'>> = {}
): string {
	return store.add(backend, fill);
}

/**
 * Change entry `id`. A change to its backend, address, key, model or options
 * forgets what a probe saw; a new model or backend renames it, unless the
 * user named it.
 */
export function updateImageModel(id: string, patch: Partial<Omit<ImageModelEntry, 'id'>>): void {
	store.update(id, patch);
}

/** Name entry `id`; an empty name gives it back its model's. */
export function renameImageModel(id: string, name: string): void {
	store.rename(id, name);
}

/** Move entry `id` up (-1) or down (+1) the list. */
export function moveImageModel(id: string, delta: -1 | 1): void {
	store.move(id, delta);
}

export function removeImageModel(id: string): void {
	store.remove(id);
}

/** Turn entry `id` on or off, keeping it and its place in the list. */
export function setImageModelEnabled(id: string, on: boolean): void {
	store.setEnabled(id, on);
}

/**
 * Remember what a probe of entry `id` said it can do, so the tools and the
 * prompt can say so without asking every server first. Nothing is written
 * when it is what was already kept.
 */
export function saveImageCaps(id: string, caps: ImageBackendCapabilities): void {
	store.saveCaps(id, caps);
}

/**
 * The key a call for `e` sends: its named key's value, or none. A ComfyUI or
 * Lemonade entry waits for its old key to become a named one first.
 */
export async function imageEntryApiKey(e: ImageModelEntry): Promise<string> {
	if (!e.keyId && (e.backend === 'comfyui' || e.backend === 'lemonade')) {
		await imageKeysReady();
		// A backend built before the migration holds the entry as it was.
		e = imageEntryById(e.id) ?? e;
	}
	return e.keyId ? toolchestKeyFor(e.keyId) : '';
}

/**
 * The entry a job `handle` was sent for, for `resume`: the saved one with its
 * id, else one made from the handle alone (a model since removed, or a handle
 * from before the list, which names none). Either way `resume` asks the
 * server and key the handle names.
 */
export function imageEntryForHandle(handle: ImageJobHandle): ImageModelEntry | null {
	if (handle.backend === 'none') return null;
	const saved = allImageEntries().find(
		(e) => e.id === handle.entryId && e.backend === handle.backend
	);
	if (saved) return saved;
	return store.blank(handle.backend, {
		id: handle.entryId || handle.backend,
		url: handle.baseUrl,
		keyId: handle.extra?.keyId ?? null,
		model: handle.model
	});
}
