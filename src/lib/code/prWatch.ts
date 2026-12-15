/**
 * Follow core's PR events: `codePrChanged` redraws every badge for the
 * session, in the window and in a browser alike, and `codePrEvent` notifies
 * in the main window. Their own module, as `#lib/tasks/watch.ts`: the event
 * bridge's imports reach the tool registry, which the Code store can't
 * import.
 */
import { registerCoreEventListener } from '#lib/stores/coreEventBridge.svelte.ts';
import { notePrChanged } from '#lib/code/pr.svelte.ts';
import { notifyPrEvent } from '#lib/code/prNotify.ts';

/** Keep this page's badges current; returns the function that stops. */
export function watchCorePrRows(): () => void {
	return registerCoreEventListener((event) => {
		if (event.type === 'codePrChanged') {
			notePrChanged(event.session_id, event.row, event.error ?? null);
		}
	});
}

/** Main window only: notify about each PR event the watcher publishes. */
export function notifyCorePrEvents(): () => void {
	return registerCoreEventListener((event) => {
		if (event.type === 'codePrEvent') {
			notifyPrEvent({ sessionId: event.session_id, event: event.event, row: event.row });
		}
	});
}
