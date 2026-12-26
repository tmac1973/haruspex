/** What Settings → Audio → Conversation voice offers (Rust's `pocket_tts`). */
import type { PresetVoice } from '#lib/ipc/gen/PresetVoice.ts';

/**
 * Kyutai's voices, by their names there. They don't say who speaks, so each
 * is described by its measured pitch: under 140 Hz is low, over 180 Hz high.
 */
const PRESETS: Record<PresetVoice, string> = {
	anna: 'Anna (high voice)',
	azelma: 'Azelma (high voice)',
	caro: 'Caro (medium voice)',
	eponine: 'Eponine (medium voice)',
	alba: 'Alba (low voice)',
	bill: 'Bill (low voice)',
	charles: 'Charles (low voice)'
};

/** The preset voices, as the setting's values and what they are called. */
export const POCKET_VOICES: readonly { value: string; name: string }[] = Object.entries(
	PRESETS
).map(([id, name]) => ({ value: `pocket:${id}`, name }));

/** The setting's value for a copy of saved voice `id`. */
export function savedVoiceValue(id: string): string {
	return `saved:${id}`;
}

/** The setting's value for Kokoro, in Settings → Audio's text-to-speech voice. */
export const KOKORO = 'kokoro';
