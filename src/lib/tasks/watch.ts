/**
 * Follow core's `taskChanged` events into the task store, in a browser on
 * Remote control. The window hears the registry's own `task://changed`
 * events instead. Its own module, as `#lib/stores/memoryWatch.ts`: the event
 * bridge's imports reach the tool registry, which reads the task store.
 */
import { registerCoreEventListener } from '#lib/stores/coreEventBridge.svelte.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import { upsertTask } from '#lib/tasks/store.svelte.ts';
import type { BackgroundTask } from '#lib/tasks/types.ts';

/** Start following; returns the function that stops. A no-op in the window. */
export function watchCoreTaskChanges(): () => void {
	if (isTauriRuntime()) return () => {};
	return registerCoreEventListener((event) => {
		if (event.type === 'taskChanged') upsertTask(event.task as BackgroundTask);
	});
}
