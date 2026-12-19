/**
 * Registers every music backend. Import this, not `./registry.ts`, from
 * anything that builds a backend from an entry.
 */

import '#lib/music/toolchest/backend.ts';
import '#lib/music/ace/backend.ts';

export { musicBackendForEntry, musicBackendKinds } from '#lib/music/registry.ts';
export type { MusicBackend } from '#lib/music/backend.ts';
export * from '#lib/music/types.ts';
