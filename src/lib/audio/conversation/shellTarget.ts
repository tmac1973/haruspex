import type { ConversationTarget } from '#lib/audio/conversation/target.ts';
import { setActiveTab } from '#lib/stores/activeTab.svelte.ts';
import { closeSettings } from '#lib/stores/settingsNav.svelte.ts';
import { getShellSessions, setActiveShell, SHELL_NOT_READY } from '#lib/stores/shell.svelte.ts';

/** The assistant of the Shell tab `id`, open in this window. */
export function shellTarget(id: string): ConversationTarget {
	const session = () => getShellSessions().find((s) => s.id === id);
	return {
		surface: 'shell',
		key: id,
		sessionId: () => session()?.coreSessionId ?? id,
		label: () => session()?.name ?? 'Shell',
		busy: () => session()?.isSubmitting ?? false,
		spoken: () => session()?.spoken ?? false,
		aloud: () => session()?.aloud ?? false,
		blocked: () => (session()?.boundSessionId == null ? SHELL_NOT_READY : null),
		send: async (text, interrupts) => (await session()?.say(text, interrupts)) ?? false,
		cancel: () => session()?.cancelTurn(),
		checkpoint: () => session()?.checkpoint ?? null,
		resolveCheckpoint: (decision) => session()?.resolveCheckpoint(decision),
		show: () => {
			closeSettings();
			setActiveTab('shell');
			setActiveShell(id);
			session()?.setSidebarOpen(true);
		},
		closed: () => session() === undefined
	};
}
