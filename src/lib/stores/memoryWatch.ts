/**
 * Follow core's `memoryChanged` events into the memory store. Its own module:
 * the event bridge's imports reach the tool registry, which reads the memory
 * store, so the store can't import the bridge.
 */
import { registerCoreEventListener } from '#lib/stores/coreEventBridge.svelte.ts';
import { noteMemoryChanged } from '#lib/stores/memory.svelte.ts';

/** Start following; returns the function that stops. */
export function watchCoreMemoryChanges(): () => void {
	return registerCoreEventListener((event) => {
		if (event.type === 'memoryChanged') noteMemoryChanged();
	});
}
