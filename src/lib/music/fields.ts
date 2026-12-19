/**
 * Settings → Music generation's single-backend fields from before the list,
 * as an install may still have them stored: the saved list (`musicModels`)
 * is seeded from them once. Reads no settings itself, so the settings store
 * can use it. Core's `settings::seed_music_models` does the same at startup
 * and drops the fields, so a server no window has loaded has the list too.
 */

import { servedByOf } from '#lib/generation/entry.ts';
import type { MusicBackendKind, MusicModelEntry } from '#lib/music/types.ts';

/** The id of the entry these fields describe, kept by the entry seeded from them. */
export const LEGACY_MUSIC_ENTRY_ID = 'legacy';

/** The old fields, as stored. */
export interface LegacyMusicFields {
	musicBackendKind?: 'none' | MusicBackendKind;
	musicToolchestBaseUrl?: string;
	musicToolchestApiKeyId?: string | null;
	musicToolchestModelId?: string;
	musicAceBaseUrl?: string;
	musicAceModel?: string;
}

/** Every old field's name. */
export const LEGACY_MUSIC_FIELDS = [
	'musicBackendKind',
	'musicToolchestBaseUrl',
	'musicToolchestApiKeyId',
	'musicToolchestModelId',
	'musicAceBaseUrl',
	'musicAceModel'
] as const satisfies readonly (keyof LegacyMusicFields)[];

/** What each backend is called where no model names it. */
export const MUSIC_BACKEND_LABEL: Record<MusicBackendKind, string> = {
	'llama-toolchest': 'llama-toolchest',
	'ace-server': 'ace-server'
};

/** Which backend `e` runs on, for a tool's answer: "ace-server at compute2:8080". */
export function musicServedBy(e: Pick<MusicModelEntry, 'backend' | 'url'>): string {
	return servedByOf(MUSIC_BACKEND_LABEL[e.backend], e.url);
}

/**
 * A name for `e` that needs no probe: the instance or synthesis model, or the
 * backend's name for an ace-server left on its own model.
 */
export function defaultMusicName(e: Pick<MusicModelEntry, 'backend' | 'model'>): string {
	const model = e.model.trim();
	if (model) return model;
	return e.backend === 'ace-server' ? 'ace-server' : 'Music model';
}

/** The list as the old fields describe it: none for None, else the one entry. */
export function musicModelsFromFields(s: LegacyMusicFields): MusicModelEntry[] {
	const kind = s.musicBackendKind ?? 'none';
	if (kind !== 'llama-toolchest' && kind !== 'ace-server') return [];
	const ace = kind === 'ace-server';
	const model = ((ace ? s.musicAceModel : s.musicToolchestModelId) ?? '').trim();
	return [
		{
			id: LEGACY_MUSIC_ENTRY_ID,
			name: defaultMusicName({ backend: kind, model }),
			backend: kind,
			url: ((ace ? s.musicAceBaseUrl : s.musicToolchestBaseUrl) ?? '').trim(),
			keyId: ace ? null : (s.musicToolchestApiKeyId ?? null),
			model,
			options: {},
			caps: null,
			capsAt: null,
			renamed: false
		}
	];
}
