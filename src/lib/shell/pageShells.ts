import { sendRpcLeaving } from '#lib/ipc/transport.ts';
import { getShellSessions } from '#lib/stores/shell.svelte.ts';

/**
 * End a browser page's shells when the page closes or reloads. Nothing can
 * come back to them: a page that opens starts shells of its own. The window's
 * end with Haruspex. Returns how to stop watching.
 */
export function endShellsWithPage(): () => void {
	const leave = (event: PageTransitionEvent) => {
		// Kept whole for the browser's Back button, which may show it again.
		if (event.persisted) return;
		for (const { boundSessionId } of getShellSessions())
			if (boundSessionId != null) sendRpcLeaving('shell_kill', { sessionId: boundSessionId });
	};
	window.addEventListener('pagehide', leave);
	return () => window.removeEventListener('pagehide', leave);
}
