import type { ConversationTarget } from '#lib/audio/conversation/target.ts';
import { sessionLabel } from '#lib/code/sessionList.ts';
import { setActiveTab } from '#lib/stores/activeTab.svelte.ts';
import { getOpenSessions, setActiveSession } from '#lib/stores/code.svelte.ts';
import { closeSettings } from '#lib/stores/settingsNav.svelte.ts';

/** The Code session `id`, open in this window. */
export function codeTarget(id: string): ConversationTarget {
	const session = () => getOpenSessions().find((s) => s.id === id);
	return {
		surface: 'code',
		key: id,
		sessionId: () => id,
		label: () => {
			const s = session();
			return s ? sessionLabel(s) : 'Code';
		},
		busy: () => session()?.busy ?? false,
		spoken: () => session()?.spoken ?? false,
		aloud: () => session()?.aloud ?? false,
		blocked: () => {
			const s = session();
			return s?.folderMissing ? `Folder not found: ${s.root}` : null;
		},
		send: async (text, interrupts) => (await session()?.say(text, interrupts)) ?? false,
		cancel: () => session()?.stop(),
		checkpoint: () => session()?.pauseCheckpoint ?? null,
		resolveCheckpoint: (decision) => session()?.resolveCheckpoint(decision),
		show: () => {
			closeSettings();
			setActiveTab('code');
			setActiveSession(id);
		},
		closed: () => session() === undefined
	};
}
