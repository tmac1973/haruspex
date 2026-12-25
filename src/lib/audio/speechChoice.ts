/** What Settings → Audio offers for voice input: its model and its language. */
import type { SpeechModel } from '#lib/ipc/gen/SpeechModel.ts';

/** `value` as a speech model: Nano unless it is large-v3-turbo. base.en, the
 *  default before Nano, is Nano now. */
export function speechModel(value: unknown): SpeechModel {
	return value === 'large-v3-turbo' ? value : 'nano';
}

/**
 * Settings → Audio → Spoken language: the languages Cohere's Nano knows
 * (`NANO_LANGUAGES` in services' `stt.rs`), or `auto` for it to find out.
 */
export const SPEECH_LANGUAGES = [
	{ id: 'en', name: 'English' },
	{ id: 'ar', name: 'Arabic' },
	{ id: 'zh', name: 'Chinese' },
	{ id: 'nl', name: 'Dutch' },
	{ id: 'fr', name: 'French' },
	{ id: 'de', name: 'German' },
	{ id: 'el', name: 'Greek' },
	{ id: 'it', name: 'Italian' },
	{ id: 'ja', name: 'Japanese' },
	{ id: 'ko', name: 'Korean' },
	{ id: 'pl', name: 'Polish' },
	{ id: 'pt', name: 'Portuguese' },
	{ id: 'es', name: 'Spanish' },
	{ id: 'vi', name: 'Vietnamese' },
	{ id: 'auto', name: 'Detect' }
] as const;

export type SpeechLanguage = (typeof SPEECH_LANGUAGES)[number]['id'];

/** `value` as a spoken language, English when it isn't one. */
export function speechLanguage(value: unknown): SpeechLanguage {
	return SPEECH_LANGUAGES.find((l) => l.id === value)?.id ?? 'en';
}
