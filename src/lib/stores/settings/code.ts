// Code tab helpers and skills settings mutations.

import type { SkillsConfig } from '#lib/stores/settings/types.ts';
import { commit, getSettings } from '#lib/stores/settings/state.ts';

/** Turn a helper on or off (Settings → Code → Helpers). */
export function setCodeHelper(id: string, on: boolean): void {
	commit({ ...getSettings(), codeHelpers: { ...getSettings().codeHelpers, [id]: on } });
}

/** Store one helper's own getSettings() (Settings → Code → Helpers), whole. */
export function setCodeHelperConfig(id: string, value: unknown): void {
	commit({
		...getSettings(),
		codeHelperConfig: { ...getSettings().codeHelperConfig, [id]: value }
	});
}

export function updateSkills(partial: Partial<SkillsConfig>): void {
	commit({ ...getSettings(), skills: { ...getSettings().skills, ...partial } });
}

/**
 * Merge a partial update into the inferenceBackend sub-object. Callers
 * shouldn't have to rebuild the full config just to flip one field.
 */
