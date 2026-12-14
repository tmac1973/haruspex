/**
 * Follow core's `codeSessionRenamed` events: core names a session after its
 * first turn (`code::session_title`), and an open session shows the name.
 * Its own module, as `memoryWatch.ts` is: the event bridge's imports reach
 * the tool registry, which the Code store can't import.
 */
import { registerCoreEventListener } from '#lib/stores/coreEventBridge.svelte.ts';
import { getOpenSessions } from '#lib/stores/code/registry.svelte.ts';

/** Show `title` on the open session `id`, unless it has a name by now. */
export function noteSessionRenamed(id: string, title: string): void {
	const session = getOpenSessions().find((s) => s.id === id);
	if (!session || session.title || !title) return;
	session.title = title;
	session.named = true;
}

/** Start following; returns the function that stops. */
export function watchCoreSessionTitles(): () => void {
	return registerCoreEventListener((event) => {
		if (event.type === 'codeSessionRenamed') noteSessionRenamed(event.session_id, event.title);
	});
}
