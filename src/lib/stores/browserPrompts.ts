/**
 * What a turn sent over Remote control asks, shown in the desktop's window
 * too. A browser sent it, or another computer's Haruspex: core doesn't say
 * which, so neither does the dialog.
 *
 * Core sends the question to them (`promptRequest`), and every window hears
 * of it. One window shows it: the session's own when it was popped out,
 * else the main one. Whichever screen answers first wins; core then takes the
 * others' dialogs down. The other way round, a browser shows the window's own
 * questions (`stores/windowPrompts.ts`).
 */
import { getCurrentWindow } from '@tauri-apps/api/window';
import { WebviewWindow } from '@tauri-apps/api/webviewWindow';

import { sessionLabel } from '#lib/code/sessionList.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import type { PromptOrigin } from '#lib/stores/approvalQueue.svelte.ts';

/**
 * How long a browser has to answer by itself, as it does for what was allowed
 * for the whole session there: no dialog comes up here only to go at once.
 */
export const BROWSER_ANSWERS_MS = 400;

/** A guest's chat (`http_api/guests.rs`): only the guest answers what it asks. */
const isGuestChat = (sessionId: string): boolean => sessionId.startsWith('guest-');

/** Whether this is the window that shows `sessionId`'s questions (`window_for_session` in Rust). */
async function isItsWindow(sessionId: string): Promise<boolean> {
	const here = getCurrentWindow().label;
	const popOuts = [`code-${sessionId}`, `shell-${sessionId}`];
	if (popOuts.includes(here)) return true;
	if (here !== 'main') return false;
	const open = await Promise.all(
		popOuts.map((label) => WebviewWindow.getByLabel(label).catch(() => null))
	);
	return open.every((popOut) => popOut === null);
}

/** What the turn belongs to: a Code session's name or a chat's. Empty for a shell or a notebook. */
async function nameOf(sessionId: string): Promise<string> {
	const [sessions, chats] = await Promise.all([
		rpc.code_session_list().catch(() => []),
		rpc.db_list_conversations().catch(() => [])
	]);
	const session = sessions.find((s) => s.id === sessionId);
	return session ? sessionLabel(session) : (chats.find((c) => c.id === sessionId)?.title ?? '');
}

/**
 * Who asks, for the dialog this window is to open for a question of
 * `sessionId`'s. Null when it is to open none: it is another window's to
 * show, or a guest's, or `answered` aborted meanwhile.
 */
export async function browserOrigin(
	sessionId: string,
	answered: AbortSignal
): Promise<PromptOrigin | null> {
	if (isGuestChat(sessionId) || !(await isItsWindow(sessionId))) return null;
	const [name] = await Promise.all([
		nameOf(sessionId),
		new Promise((done) => setTimeout(done, BROWSER_ANSWERS_MS))
	]);
	if (answered.aborted) return null;
	return {
		peerId: 'remote-control',
		name: 'Remote control',
		label: name ? `From Remote control: ${name}` : 'From Remote control',
		title:
			'A turn sent from a browser or another computer asks this. Answer here or there: the first answer counts.'
	};
}
