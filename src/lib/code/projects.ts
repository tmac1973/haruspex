/**
 * New projects: folders made by name in the user's projects folder
 * (`codeProjectsFolder`, Settings → Code), and picking a folder a Code
 * session or that setting can use.
 */
import { folderExists, resolveCodeFolder, type CodeLocation } from '#lib/code/db.ts';
import { wslShare } from '#lib/code/paths.ts';
import { pickFolder } from '#lib/ipc/pickFolder.svelte.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import { getSettings, updateSettings } from '#lib/stores/settings.ts';

/**
 * The folder picker, on the distro's share for one; a share pick is split
 * into distro and path. Null when the user cancels.
 */
export async function browseCodeFolder(
	title: string,
	opts: { distro?: string; start?: string } = {}
): Promise<CodeLocation | null> {
	const dir = await pickFolder({
		title,
		defaultPath: opts.distro ? wslShare(opts.distro, opts.start || '/home') : opts.start
	});
	if (typeof dir !== 'string') return null;
	// The browser's picker gives a canonical host path; core checks it again.
	return isTauriRuntime() ? resolveCodeFolder(dir, null) : { root: dir, wslDistro: null };
}

/** The projects folder in Settings, or null while none is set. */
export function projectsFolder(): CodeLocation | null {
	const s = getSettings();
	if (!s.codeProjectsFolder) return null;
	return { root: s.codeProjectsFolder, wslDistro: s.codeProjectsWslDistro || null };
}

/** Save `folder` as the projects folder; null clears it. Throws when it isn't there. */
export async function saveProjectsFolder(folder: CodeLocation | null): Promise<void> {
	if (folder && !(await folderExists(folder.root, folder.wslDistro))) {
		throw new Error(`There is no folder ${folder.root}.`);
	}
	updateSettings({
		codeProjectsFolder: folder?.root ?? '',
		codeProjectsWslDistro: folder?.wslDistro ?? ''
	});
}

/** Pick the projects folder and save it. Null when the user cancels. */
export async function chooseProjectsFolder(): Promise<CodeLocation | null> {
	const now = projectsFolder();
	const picked = await browseCodeFolder('Choose your projects folder', {
		distro: now?.wslDistro ?? undefined,
		start: now?.root
	});
	if (picked) await saveProjectsFolder(picked);
	return picked;
}

/** Where a project called `name` goes, for showing. */
export function projectPath(folder: CodeLocation, name: string): string {
	const sep = !folder.wslDistro && /^[a-z]:/i.test(folder.root) ? '\\' : '/';
	return `${folder.root.replace(/[/\\]+$/, '')}${sep}${name.trim()}`;
}
