/**
 * Follow core's `accessChanged` events, so that an open page offers what an
 * admin just allowed and stops offering what they took back. Its own module,
 * as `memoryWatch.ts` is.
 */
import {
	registerCoreEventListener,
	registerResyncListener
} from '#lib/stores/coreEventBridge.svelte.ts';
import { refreshSessionRole } from '#lib/stores/sessionRole.svelte.ts';

/** Start following; returns the function that stops. */
export function watchAccessChanges(): () => void {
	const stops = [
		registerCoreEventListener((event) => {
			if (event.type === 'accessChanged') void refreshSessionRole();
		}),
		// Events were missed: it may have been one of them.
		registerResyncListener(() => void refreshSessionRole())
	];
	return () => stops.forEach((stop) => stop());
}
