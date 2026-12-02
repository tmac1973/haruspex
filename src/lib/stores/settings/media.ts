// Media / generation server helpers and legacy image field cleanup.

import { LEGACY_IMAGE_FIELDS, type LegacyImageFields } from '#lib/image/fields.ts';
import type { AppSettings } from '#lib/stores/settings/types.ts';
import { commit, getSettings } from '#lib/stores/settings/state.ts';

export { normalizeServerUrl, seedGenerationServers } from '#lib/stores/settings/loader.ts';

/**
 * Drop Settings → Image generation's fields from before the image model list, which an
 * older install still has stored. For `#lib/image/keys.ts`, once it has moved
 * their keys; nothing is written when none is there.
 */
export function forgetLegacyImageFields(): void {
	const stored = getSettings() as AppSettings & LegacyImageFields;
	if (!LEGACY_IMAGE_FIELDS.some((f) => f in stored)) return;
	const next: Record<string, unknown> = { ...stored };
	for (const f of LEGACY_IMAGE_FIELDS) delete next[f];
	commit(next as unknown as AppSettings);
}
