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

/** One take a background sound task made, kept in the audio cache. */
export interface SoundTaskTake {
	hash: string;
	title: string;
	seed: number;
	seconds: number;
}

/**
 * A finished background `generate_sound` task's result, as Rust records it
 * (`sound::task_result`): the answer its notice carries, and the takes its
 * card plays.
 */
export interface SoundTaskResult {
	title: string;
	answer: string;
	servedBy: string;
	takes: SoundTaskTake[];
}
