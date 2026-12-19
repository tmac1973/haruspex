/**
 * The interface every music backend implements, one per music model
 * (`#lib/music/registry.ts` builds it from an entry), as
 * `videogen/backend.ts` does for clips.
 */

import type {
	MusicBackendKind,
	MusicCaps,
	MusicGenerateOptions,
	MusicJobHandle,
	MusicRequest,
	MusicResult
} from '#lib/music/types.ts';
import type { ModelOption, ProbeResult } from '#lib/image/backend.ts';

export type { ModelOption, ProbeResult };

export interface MusicBackend {
	kind: MusicBackendKind;
	/** Is it reachable and usable? Lists the server's models when it can. */
	probe(signal?: AbortSignal): Promise<ProbeResult>;
	/** What the entry's model can do, asked of its server. */
	capabilities(signal?: AbortSignal): Promise<MusicCaps>;
	generate(req: MusicRequest, opts?: MusicGenerateOptions): Promise<MusicResult>;
	/**
	 * Follow a job `generate` reported through `onHandle` to its end, from a
	 * later run of the app; `req` is the request it was sent for. The handle
	 * names the server, whatever Settings says now.
	 */
	resume(
		handle: MusicJobHandle,
		req: MusicRequest,
		opts?: MusicGenerateOptions
	): Promise<MusicResult>;
}
