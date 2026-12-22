import { rpc } from '#lib/ipc/rpc.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import { showToast } from '#lib/stores/toasts.svelte.ts';
import { urlForReport } from '#lib/utils/http.ts';

/**
 * Open a web address in the user's browser, through Rust's `open_url` (see
 * the layout's `openExternalLinks` for why not the webview). A failure is
 * logged and then thrown, for a caller that shows its own error; most want
 * `openInBrowser`. In a browser (Remote control) it opens a new tab.
 */
export async function openUrl(url: string): Promise<void> {
	if (!isTauriRuntime()) {
		window.open(url, '_blank', 'noopener');
		return;
	}
	try {
		await rpc.open_url({ url });
	} catch (err) {
		console.error('open_url failed:', urlForReport(url), err);
		throw err;
	}
}

/**
 * `openUrl` that never throws: a failure is logged and shown as a toast, so
 * a click handler can call it with `void`.
 */
export async function openInBrowser(url: string): Promise<void> {
	try {
		await openUrl(url);
	} catch {
		showToast("Couldn't open link in your browser", { kind: 'error' });
	}
}
