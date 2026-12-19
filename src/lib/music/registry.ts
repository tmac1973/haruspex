/**
 * Music-backend registry: each backend kind registers a factory that builds a
 * `MusicBackend` for one entry (one model on one server), and callers ask for
 * an entry's backend instead of branching on its kind.
 *
 * Import `./index.ts` (the registration barrel), not this module, from
 * anything that needs the built-in backends registered.
 */

import type { MusicBackend } from '#lib/music/backend.ts';
import type { MusicBackendKind, MusicGenerateOptions, MusicModelEntry } from '#lib/music/types.ts';
import { entryConfigKey } from '#lib/generation/entry.ts';

type Factory = (entry: MusicModelEntry) => MusicBackend;

const kinds = new Map<MusicBackendKind, Factory>();

/** Built backends by kind and entry id, with the config they were built from. */
const built = new Map<string, { key: string; backend: MusicBackend }>();

/** Register the factory that builds `kind`'s backend for an entry. */
export function registerMusicBackendKind(kind: MusicBackendKind, factory: Factory): void {
	kinds.set(kind, factory);
	built.clear();
}

/** Whether `kind` has a backend: the kinds Settings may offer. */
export function musicBackendKinds(): MusicBackendKind[] {
	return [...kinds.keys()];
}

/**
 * The backend for `entry`, built once and kept until the entry's address,
 * key or model change. Every handle it reports names the entry. Undefined
 * when its kind isn't registered.
 */
export function musicBackendForEntry(entry: MusicModelEntry): MusicBackend | undefined {
	const factory = kinds.get(entry.backend);
	if (!factory) return undefined;
	const key = entryConfigKey(entry);
	const slot = `${entry.backend} ${entry.id}`;
	const have = built.get(slot);
	if (have?.key === key) return have.backend;
	const inner = factory(entry);
	const own = (opts?: MusicGenerateOptions): MusicGenerateOptions | undefined =>
		opts?.onHandle
			? { ...opts, onHandle: (h) => opts.onHandle!({ ...h, entryId: entry.id }) }
			: opts;
	const backend: MusicBackend = {
		...inner,
		generate: (req, opts) => inner.generate(req, own(opts)),
		resume: (handle, req, opts) => inner.resume(handle, req, own(opts))
	};
	built.set(slot, { key, backend });
	return backend;
}
