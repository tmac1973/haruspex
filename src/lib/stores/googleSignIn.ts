/**
 * Sign in with Google for Settings → Integrations → Calendar & Contacts.
 *
 * The window runs the whole consent in this computer's browser
 * (`google_sign_in`). A browser on another device, on haruspex-server,
 * can't: the computer Haruspex runs on starts the sign-in and hands back
 * Google's consent page, which opens in a tab here. Haruspex's built-in
 * client sends that tab back to a `127.0.0.1` address this browser can't
 * load, so the user pastes the address it ended on (`onPaste`, then
 * `pasteGoogleSignIn`). A server with a Web client of its own
 * (`--google-client`) gets the answer at its own address and needs no paste.
 */
import { callRpc, isTauriRuntime } from '#lib/ipc/transport.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { getSettings } from '#lib/stores/settings.ts';
import type { GoogleSignIn } from '#lib/ipc/gen/GoogleSignIn.ts';
import type { GoogleBrowserSignIn } from '#lib/ipc/gen/GoogleBrowserSignIn.ts';

export async function signInWithGoogle(
	accountId: string,
	onPaste?: () => void
): Promise<GoogleSignIn> {
	if (isTauriRuntime()) {
		return rpc.google_sign_in({ accountId, proxy: getSettings().proxy });
	}
	// Opened before the first await, so the click's permission covers it.
	const tab = window.open('', '_blank');
	if (tab) tab.opener = null;
	let started: GoogleBrowserSignIn;
	try {
		started = await callRpc<GoogleBrowserSignIn>('google_browser_sign_in_start', {
			accountId,
			origin: window.location.origin
		});
	} catch (e) {
		tab?.close();
		throw e;
	}
	if (tab) tab.location.href = started.url;
	else window.open(started.url, '_blank', 'noopener');
	if (started.paste) onPaste?.();
	return callRpc<GoogleSignIn>('google_browser_sign_in_wait', { accountId });
}

/** Finish a browser's sign-in with the address its tab ended on. */
export async function pasteGoogleSignIn(url: string): Promise<void> {
	await callRpc('oauth_sign_in_paste', { url });
}

/** Stop a browser's sign-in. The window's ends when its browser tab does. */
export async function cancelGoogleSignIn(accountId: string): Promise<void> {
	if (isTauriRuntime()) return;
	await callRpc('google_browser_sign_in_cancel', { accountId });
}
