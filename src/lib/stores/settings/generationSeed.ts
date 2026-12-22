/**
 * The generation servers an install from before Settings saved them is
 * seeded with: every address its single-backend image, music and video
 * fields named, once each.
 */

import type { LegacyImageFields } from '#lib/image/fields.ts';
import type { LegacyMusicFields } from '#lib/music/fields.ts';
import type { LegacyVideoFields } from '#lib/videogen/fields.ts';
import type { AppSettings, GenerationServer } from '#lib/stores/settings/types.ts';
import { trimUrl } from '#lib/utils/http.ts';

export function normalizeServerUrl(url: string): string {
	return trimUrl(url);
}

export function seedGenerationServers(
	s: Partial<AppSettings> & LegacyImageFields & LegacyVideoFields & LegacyMusicFields
): GenerationServer[] {
	const found: GenerationServer[] = [
		{ kind: 'comfyui', url: s.imageBackendBaseUrl ?? '', keyId: null },
		{ kind: 'lemonade', url: s.imageLemonadeBaseUrl ?? '', keyId: null },
		{
			kind: 'llama-toolchest',
			url: s.imageToolchestBaseUrl ?? '',
			keyId: s.imageToolchestApiKeyId ?? null
		},
		{
			kind: 'llama-toolchest',
			url: s.musicToolchestBaseUrl ?? '',
			keyId: s.musicToolchestApiKeyId ?? null
		},
		{
			kind: 'llama-toolchest',
			url: s.videoGenToolchestBaseUrl ?? '',
			keyId: s.videoGenToolchestApiKeyId ?? null
		},
		{ kind: 'ace-server', url: s.musicAceBaseUrl ?? '', keyId: null }
	];
	const out: GenerationServer[] = [];
	for (const f of found) {
		const url = normalizeServerUrl(f.url);
		if (url && !out.some((o) => o.kind === f.kind && o.url === url)) out.push({ ...f, url });
	}
	return out;
}
