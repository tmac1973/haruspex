import { invoke } from '@tauri-apps/api/core';

/**
 * The model's scratch folder: a place outside the working directory for its
 * own temporary files — a probe script, a command's captured output, a commit
 * message for `git commit -F`. Rust keeps the root in the app's cache folder,
 * lets the file tools reach any path inside it, and clears subfolders nobody
 * has used for a week (`fs_tools/scratch.rs`). Each working directory gets
 * its own subfolder, so two projects never share a file name.
 *
 * Loaded once at startup, so the prompt builders can stay synchronous. Null
 * until then, and where Rust has none (a test, the web client): every surface
 * then says nothing about scratch.
 */
let root: string | null = null;

export async function loadScratchRoot(): Promise<void> {
	root = await invoke<string | null>('agent_scratch_root').catch(() => null);
}

/** Test seam. */
export function _setScratchRoot(r: string | null): void {
	root = r;
}

/** FNV-1a, 32 bits, as hex: a short, stable name for a folder path. */
function hash(s: string): string {
	let h = 0x811c9dc5;
	for (let i = 0; i < s.length; i++) {
		h ^= s.charCodeAt(i);
		h = Math.imul(h, 0x01000193);
	}
	return (h >>> 0).toString(16).padStart(8, '0');
}

/**
 * The scratch folder for `workingDir`: `<root>/<folder name>-<hash>`, the name
 * so a person can tell them apart, the hash so two `src` folders don't meet.
 * It need not exist yet: the first write creates it.
 */
export function scratchDir(workingDir: string | null | undefined): string | null {
	if (!root) return null;
	const sep = root.includes('\\') && !root.includes('/') ? '\\' : '/';
	const dir = (workingDir ?? '').replace(/[\\/]+$/, '');
	const base = (dir.split(/[\\/]/).pop() ?? '')
		.replace(/[^A-Za-z0-9._-]+/g, '-')
		.replace(/^[.-]+|-+$/g, '')
		.slice(0, 40);
	const name = `${base || 'session'}-${hash(dir)}`;
	return `${root.replace(/[\\/]+$/, '')}${sep}${name}`;
}

function norm(p: string): string {
	return p.replace(/\\/g, '/').replace(/\/+/g, '/');
}

/**
 * Whether `path` is an absolute path inside a scratch subfolder, with no `..`
 * to climb out. Rust checks again with symlinks resolved; this is for the
 * frontend's own guards (a job's write root, the shell boundary).
 */
export function isScratchPath(path: unknown): boolean {
	if (!root || typeof path !== 'string') return false;
	const p = norm(path.trim());
	if (p.split('/').includes('..')) return false;
	const r = norm(root).replace(/\/+$/, '') + '/';
	const windows = /^[A-Za-z]:/.test(r);
	const [hay, needle] = windows ? [p.toLowerCase(), r.toLowerCase()] : [p, r];
	return hay.startsWith(needle) && hay.length > needle.length;
}

/** The scratch root, for the shell boundary to exempt; null when there is none. */
export function scratchRoot(): string | null {
	return root;
}

/**
 * The prompt's lines about scratch for a turn in `workingDir`, each starting
 * with `- `; empty when there is no scratch folder.
 */
export function scratchPromptLines(workingDir: string | null | undefined): string[] {
	const dir = scratchDir(workingDir);
	if (!dir) return [];
	return [
		`- Scratch folder: \`${dir}\`. Put your own temporary files here (a probe script, a command's captured output, a commit message) rather than in the working directory or /tmp.`,
		'- File tools and commands reach it by that absolute path. Leave the files there: the app clears the folder itself.'
	];
}
