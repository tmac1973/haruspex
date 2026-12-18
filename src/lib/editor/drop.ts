/**
 * Files dropped on an editor window. Those under the window's folder open
 * as tabs here; the rest open the way Code → Open → File… opens them, in
 * their own folder's window. Anything the editor can't open (a folder, a
 * PDF, a binary file) gets a toast saying so (`editor_check_files`).
 */

import { splitFilePath } from '#lib/editor/openFiles.ts';
import { basename } from '#lib/utils/basename.ts';

/** `C:\a\b` → `C:/a/b`; no trailing separator. */
function slashed(path: string): string {
	const s = path.replace(/\\/g, '/');
	return s.length > 1 ? s.replace(/\/+$/, '') : s;
}

/** `path` relative to `root`, `/`-separated, or null when it's not under it. */
export function relativeTo(root: string, path: string): string | null {
	if (!root) return null;
	const r = slashed(root);
	const p = slashed(path);
	const prefix = r.endsWith('/') ? r : r + '/';
	return p.startsWith(prefix) && p.length > prefix.length ? p.slice(prefix.length) : null;
}

export interface DropPlan {
	/** Paths relative to the window's folder, to open as tabs here. */
	here: string[];
	/** Files elsewhere, by folder, for that folder's window. */
	elsewhere: { root: string; files: string[] }[];
}

/** Sort dropped paths into this window's and other folders'. */
export function planDrop(root: string, paths: string[]): DropPlan {
	const here: string[] = [];
	const byFolder = new Map<string, string[]>();
	for (const path of paths) {
		const rel = relativeTo(root, path);
		if (rel !== null) {
			if (!here.includes(rel)) here.push(rel);
			continue;
		}
		const [dir, file] = splitFilePath(path);
		const files = byFolder.get(dir) ?? [];
		if (!files.includes(file)) files.push(file);
		byFolder.set(dir, files);
	}
	return { here, elsewhere: [...byFolder].map(([dir, files]) => ({ root: dir, files })) };
}

/** "Can't open report.pdf (not text)." for the refused ones, or null. */
export function refusedMessage(paths: string[], reasons: (string | null)[]): string | null {
	const refused = paths.flatMap((p, i) =>
		reasons[i] ? [`${basename(p) || p} (${reasons[i]})`] : []
	);
	return refused.length ? `Can't open ${refused.join(', ')}.` : null;
}

export interface DropDeps {
	/** Per path, why it can't open (`editor_check_files`). */
	check(paths: string[]): Promise<(string | null)[]>;
	/** Open tabs in this window. */
	openHere(relPaths: string[]): Promise<void>;
	/** Open files in their folder's window, as Code → Open → File… does. */
	openElsewhere(root: string, files: string[]): Promise<unknown>;
	toast(message: string): void;
}

/** Open what was dropped, and say what couldn't be. */
export async function openDropped(root: string, paths: string[], deps: DropDeps): Promise<void> {
	if (!paths.length) return;
	let reasons: (string | null)[];
	try {
		reasons = await deps.check(paths);
	} catch (e) {
		console.warn('editor_check_files failed', e);
		reasons = paths.map(() => null);
	}
	const message = refusedMessage(paths, reasons);
	if (message) deps.toast(message);
	const plan = planDrop(
		root,
		paths.filter((_, i) => !reasons[i])
	);
	const opens: Promise<unknown>[] = [];
	if (plan.here.length) opens.push(deps.openHere(plan.here));
	for (const { root: dir, files } of plan.elsewhere) opens.push(deps.openElsewhere(dir, files));
	await Promise.all(opens);
}
