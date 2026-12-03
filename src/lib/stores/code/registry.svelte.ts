import type { CodeSessionView } from '#lib/code/sessionView.ts';
import type { BackgroundWork } from '#lib/stores/code/types.ts';
import type { CodeSession } from '#lib/stores/code/state.svelte.ts';

export const sessions = $state<CodeSession[]>([]);
let activeId = $state<string | null>(null);
export const remoteViews = $state<CodeSessionView[]>([]);

export function getOpenSessions(): CodeSession[] {
	return sessions;
}

export function getAllBackgroundWork(): BackgroundWork[] {
	return sessions.flatMap((s): BackgroundWork[] => [
		...s.background
			.filter((p) => p.running)
			.map((p) => ({
				sessionId: s.id,
				kind: 'process' as const,
				id: p.id,
				label: p.command,
				stop: () => void s.stopBackground(p.id).catch(() => {})
			})),
		...s.runningBackgroundSubtasks().map((st) => ({
			sessionId: s.id,
			kind: 'subtask' as const,
			id: st.id,
			label: st.label,
			stop: () => s.stopSubtask(st.id)
		}))
	]);
}

export function getActiveSessionId(): string | null {
	return activeId;
}

export function setActiveId(id: string | null): void {
	activeId = id;
}

export function getActiveSession(): CodeSession | null {
	return sessions.find((s) => s.id === activeId) ?? null;
}

export function getOpenViews(): CodeSessionView[] {
	return [...sessions, ...remoteViews];
}

export function getActiveView(): CodeSessionView | null {
	return getOpenViews().find((s) => s.id === activeId) ?? null;
}

export function registerOpenView(view: CodeSessionView): void {
	if (!remoteViews.some((v) => v.id === view.id)) remoteViews.push(view);
	activeId = view.id;
}

export function unregisterOpenView(id: string): void {
	const idx = remoteViews.findIndex((v) => v.id === id);
	if (idx < 0) return;
	const all = getOpenViews();
	const at = all.findIndex((v) => v.id === id);
	remoteViews.splice(idx, 1);
	if (activeId === id) activeId = (all[at + 1] ?? all[at - 1] ?? null)?.id ?? null;
}

export function setActiveSession(id: string): void {
	const view = getOpenViews().find((s) => s.id === id);
	if (!view) return;
	activeId = id;
	void view.checkFolder();
}

export function adoptSession(session: CodeSession, opts: { activate?: boolean } = {}): CodeSession {
	sessions.push(session);
	if (opts.activate ?? true) activeId = session.id;
	void session.refreshBackground();
	void session.refreshGit();
	void session.checkFolder();
	return session;
}
