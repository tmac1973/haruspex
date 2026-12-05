/**
 * The folder a notebook's own chat works in. The user may pick one in the
 * chat panel (kept per notebook in `settings.notebooks.folders`, since a
 * path belongs to this computer, not to the notebook); otherwise each turn
 * gets the notebook's scratch folder (`notebook_work_dir`), so file tools
 * always have somewhere to write and a deck can become an attachment card.
 */
import { invoke } from '@tauri-apps/api/core';
import { getLiveSettings, getSettings, updateSettings } from '#lib/stores/settings.ts';

/** The folder the user picked for a notebook's chat, or null. */
export function notebookFolder(notebookId: string): string | null {
	return getSettings().notebooks?.folders?.[notebookId] ?? null;
}

/** `notebookFolder`, for a component that should update when it changes. */
export function liveNotebookFolder(notebookId: string): string | null {
	return getLiveSettings().notebooks?.folders?.[notebookId] ?? null;
}

/** Pick (or with null, forget) the folder a notebook's chat works in. */
export function setNotebookFolder(notebookId: string, dir: string | null): void {
	const notebooks = getSettings().notebooks;
	const folders = { ...(notebooks.folders ?? {}) };
	if (dir) folders[notebookId] = dir;
	else delete folders[notebookId];
	updateSettings({ notebooks: { ...notebooks, folders } });
}

/**
 * The folder a notebook's chat turn works in: the one picked for it, or the
 * notebook's scratch folder. Core works out the same folder for the turn
 * itself; the window needs it for the tools it hosts.
 */
export async function chatWorkingDir(notebookId: string): Promise<string> {
	return notebookFolder(notebookId) ?? (await invoke<string>('notebook_work_dir', { notebookId }));
}
