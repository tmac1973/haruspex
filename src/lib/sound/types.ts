/**
 * Sound effects' shapes. Settings → Sound effects keeps the sound models
 * (`soundModels`); `generate_sound` runs in Rust
 * (`haruspex-services` `host_tools::media::sound`), which reads the same list.
 */

import type { GenerationEntry } from '#lib/generation/entry.ts';

/** Which kind of server a sound model is on: only llama-toolchest so far. */
export type SoundBackendKind = 'llama-toolchest';

/** What one sound model makes, as its server reports it. */
export interface SoundCaps {
	/** The longest sound, in seconds; null when the server doesn't say. */
	maxSeconds: number | null;
	/** The most takes one call makes; null when the server doesn't say. */
	maxTakes: number | null;
}

/** One sound model on one server, as Settings → Sound effects keeps it. */
export type SoundModelEntry = GenerationEntry<SoundBackendKind, SoundCaps>;
