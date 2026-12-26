/** What Settings → Audio → Conversation voice offers (Rust's `pocket_tts`). */
import type { PresetVoice } from '#lib/ipc/gen/PresetVoice.ts';

/** Kyutai's voices, by their names there. */
const PRESETS: Record<PresetVoice, string> = {
	alba: 'Alba (Female)',
	anna: 'Anna (Female)',
	azelma: 'Azelma (Female)',
	caro: 'Caro (Female)',
	eponine: 'Eponine (Female)',
	bill: 'Bill (Male)',
	charles: 'Charles (Male)'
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
