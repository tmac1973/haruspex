/**
 * The sound models Settings → Sound effects keeps (`soundModels`), each one
 * model on one server, in the order `generate_sound` tries them: the list,
 * editing it, and asking a model's server about it.
 */

import { createGenerationEntryStore } from '#lib/generation/entryStore.ts';
import { getSettings, updateSettings } from '#lib/stores/settings.ts';
import { toolchestServer } from '#lib/toolchest/kind.ts';
import type { ToolchestInstance } from '#lib/toolchest/models.ts';
import type { ProbeResult } from '#lib/image/backend.ts';
import type { SoundBackendKind, SoundCaps, SoundModelEntry } from '#lib/sound/types.ts';

export const SOUND_BACKEND_LABEL: Record<SoundBackendKind, string> = {
	'llama-toolchest': 'llama-toolchest'
};

const store = createGenerationEntryStore<SoundBackendKind, SoundCaps>({
	read: () => getSettings().soundModels,
	write: (soundModels) => updateSettings({ soundModels }),
	defaultName: (e) => e.model.trim() || 'Sound model'
});

/** Every sound model Settings keeps, turned off or not. */
export const allSoundEntries = (): SoundModelEntry[] => store.all();

/** The sound models that are turned on, in the order they are tried. */
export const soundEntries = (): SoundModelEntry[] => store.enabled();

/** Whether any sound model is on: what offers `generate_sound`. */
export const soundOn = (): boolean => soundEntries().length > 0;

export const soundEntryById = (id: string): SoundModelEntry | undefined => store.byId(id);

/** A new entry at the end of the list, with `fill`; its id. */
export function addSoundModel(fill: Partial<Pick<SoundModelEntry, 'url' | 'keyId'>> = {}): string {
	return store.add('llama-toolchest', fill);
}

/** Change entry `id`; a new address, key or model forgets what a probe saw. */
export function updateSoundModel(id: string, patch: Partial<Omit<SoundModelEntry, 'id'>>): void {
	store.update(id, patch);
}

/** Name entry `id`; an empty name gives it back its model's. */
export function renameSoundModel(id: string, name: string): void {
	store.rename(id, name);
}

export function moveSoundModel(id: string, delta: -1 | 1): void {
	store.move(id, delta);
}

export function removeSoundModel(id: string): void {
	store.remove(id);
}

export function setSoundModelEnabled(id: string, on: boolean): void {
	store.setEnabled(id, on);
}

export function saveSoundCaps(id: string, caps: SoundCaps): void {
	store.saveCaps(id, caps);
}

/** What a sound instance's `/v1/models` entry says it makes. */
export function soundCapsOf(i: ToolchestInstance | undefined): SoundCaps {
	return { maxSeconds: i?.sound?.maxSeconds ?? null, maxTakes: i?.sound?.maxTakes ?? null };
}

/** "Up to 30 s, 8 takes at once", for the list. */
export function soundCapabilityLine(caps: SoundCaps): string | null {
	const parts: string[] = [];
	if (caps.maxSeconds) parts.push(`Up to ${caps.maxSeconds} s`);
	if (caps.maxTakes) parts.push(`${caps.maxTakes} takes at once`);
	return parts.length ? parts.join(', ') : null;
}

/**
 * Settings' Probe for `entry`: its server reachable with its key, and its
 * model there. What the server listed comes back too, with the chosen
 * model's caps once it answered.
 */
export async function probeSoundEntry(entry: SoundModelEntry): Promise<{
	result: ProbeResult;
	instances: ToolchestInstance[];
	caps: SoundCaps | null;
}> {
	const server = toolchestServer('sound', () => ({
		baseUrl: entry.url,
		keyId: entry.keyId,
		modelId: entry.model
	}));
	const result = await server.probe();
	return {
		result,
		instances: server.seen(),
		caps: result.ok ? soundCapsOf(server.chosen()) : null
	};
}
