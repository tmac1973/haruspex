/**
 * Animation frames for the page in a preview window. WebKit holds an iframe
 * from another origin near 30 frames a second until the user clicks or types
 * in it, so a 3D page looked slow; the window around it isn't held back. The
 * script the preview server adds to the page (`bridge.js` in
 * `haruspex-services/src/preview/`) asks for each frame, and gets it here.
 */

/** Page → window: a frame is wanted. Window → page: here it is. */
export const PREVIEW_FRAME = 'haruspex-preview-frame';

/** Answer `event` on the next frame, if `page` (the iframe's window) asked. */
export function paceFrame(event: MessageEvent, page: Window | null | undefined): void {
	if (!page || event.source !== page || event.data !== PREVIEW_FRAME) return;
	// Any origin: a page can sandbox itself into one that has no name.
	requestAnimationFrame(() => page.postMessage(PREVIEW_FRAME, '*'));
}
