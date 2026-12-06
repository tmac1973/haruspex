/**
 * Save As in a browser (Remote control, the web client): it has no save
 * dialog, so a file goes to the browser's downloads instead.
 */
import { isWebClient } from '#lib/buildFlags.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';

/** The desktop window, which has the system's save dialog. */
export function hasSaveDialog(): boolean {
	return !isWebClient && isTauriRuntime();
}

/** Download a URL the page can read (same origin, `blob:` or `data:`) as `name`. */
export function downloadUrl(url: string, name: string): void {
	const a = document.createElement('a');
	a.href = url;
	a.download = name;
	a.rel = 'noopener';
	a.click();
}

/** Download bytes or text as `name`. */
export function downloadBytes(data: Uint8Array | string, name: string, mime = ''): void {
	const blob = new Blob([data as BlobPart], { type: mime });
	const url = URL.createObjectURL(blob);
	downloadUrl(url, name);
	// The click starts the download at once; the URL is only needed until then.
	setTimeout(() => URL.revokeObjectURL(url), 60_000);
}
