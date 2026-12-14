/** Remote MCP servers' sign-in from a browser on another device. */
import { callRpc } from '#lib/ipc/transport.ts';

/**
 * A sign-in from a browser on another device (`oauth_redirect.rs`). The
 * computer Haruspex runs on starts it and hands back the consent page,
 * which opens in a tab of this browser; the service sends the answer back
 * to this page's own address. A tab opened before the first await keeps
 * the click's permission to open one.
 *
 * `onPaste` runs when the service only takes a `127.0.0.1` redirect: the
 * tab will end on a page that doesn't load, and the user pastes its
 * address back with `pasteMcpSignIn`.
 */
export async function signInFromBrowser(serverId: string, onPaste?: () => void): Promise<void> {
	const tab = window.open('', '_blank');
	if (tab) tab.opener = null;
	let started: { authorizationUrl: string; paste: boolean };
	try {
		started = await callRpc('mcp_remote_sign_in_start', {
			id: serverId,
			origin: window.location.origin
		});
	} catch (e) {
		tab?.close();
		throw e;
	}
	if (tab) tab.location.href = started.authorizationUrl;
	else window.open(started.authorizationUrl, '_blank', 'noopener');
	if (started.paste) onPaste?.();
	await callRpc('mcp_remote_sign_in_wait', { id: serverId });
}

/** Finish a browser sign-in with the address its tab ended on. */
export async function pasteMcpSignIn(url: string): Promise<void> {
	await callRpc('oauth_sign_in_paste', { url });
}
