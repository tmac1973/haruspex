/**
 * Open files from a Code session's folder in an editor window, and return at
 * once. The windows are for looking and editing by hand; nothing waits for
 * them, and an agent that needs the user's edits asks for them.
 *
 * Every Code-tab entry point comes through here: the `open_in_editor` tool,
 * file links in the transcript, and the file names on diffs.
 */

import {
	openInEditorWindows,
	describeOpens,
	type FileLines,
	type WindowOpen
} from '#lib/editor/windows.ts';
import { ioRoot } from '#lib/code/paths.ts';
import { showToast } from '#lib/stores/toasts.svelte.ts';
import { errMessage } from '#lib/utils/error.ts';

export type EditorOpened =
	{ ok: true; opens: WindowOpen[]; summary: string } | { ok: false; error: string };

/**
 * Open `files` (relative to `root`, already checked to be inside it). A WSL
 * session's window works in the distro's share (`ioRoot`).
 */
export async function openInEditor(
	root: string,
	files: string[],
	wslDistro: string | null = null,
	lines?: FileLines
): Promise<EditorOpened> {
	if (files.length === 0) return { ok: false, error: 'No files to open.' };
	const io = ioRoot(root, wslDistro);
	try {
		const opens = await (lines
			? openInEditorWindows(io, files, false, lines)
			: openInEditorWindows(io, files));
		return { ok: true, opens, summary: describeOpens(io, opens) };
	} catch (e) {
		return { ok: false, error: `The editor window could not open: ${errMessage(e)}` };
	}
}

/** A click on a file link: open it, at `line` when the link has one, and say so if that failed. */
export function openFileFromClick(
	root: string,
	file: string,
	wslDistro: string | null = null,
	line: number | null = null
): void {
	const lines = line ? { [file]: line } : undefined;
	void openInEditor(root, [file], wslDistro, lines).then((res) => {
		if (!res.ok) showToast(res.error, { kind: 'error' });
	});
}
