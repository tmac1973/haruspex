/**
 * Does a shell command reach outside its project, into Haruspex itself?
 *
 * On 2026-10-02 an unattended coding run, blocked by art its chain had failed
 * to make, read Haruspex's own database and source to find out why, then made
 * the art itself through the user's ComfyUI. Its diagnosis was right; nothing
 * had stopped it. File tools are confined to the working directory already;
 * this covers `run_command`, whose shell can touch anything the user can.
 *
 * A fence against accidents, not a sandbox: a command that builds a path at
 * run time gets past it. The prompt tells the run where its boundary is; this
 * catches the run that forgets.
 */
import { invoke } from '@tauri-apps/api/core';
import type { ProtectedTargets } from '#lib/ipc/gen/ProtectedTargets.ts';
import type { ProtectedPort } from '#lib/ipc/gen/ProtectedPort.ts';
import { imageEntries } from '#lib/image/entries.ts';
import { isLoopbackHost } from '#lib/utils/loopback.ts';
import { scratchRoot } from '#lib/agent/scratch.ts';

export interface BoundaryCheck {
	matched: boolean;
	/** "touches Haruspex's data directory", "calls Haruspex's image engine (port 8767)". */
	reasons: string[];
}

/** Forward slashes, so either spelling compares. */
function slashes(path: string): string {
	return path.replace(/\\/g, '/');
}

/**
 * A Windows path (`C:/…`), or one through WSL's mount of a Windows drive
 * (`/mnt/c/…`): compared without regard to case, as Windows does.
 */
function isWindowsPath(path: string): boolean {
	return /^[a-z]:\//i.test(path) || /^\/mnt\/[a-z]\//i.test(path);
}

/** `C:\Users\tim\x\` as a WSL distro sees it: `/mnt/c/Users/tim/x/`. Null for any other path. */
export function wslMountPath(path: string): string | null {
	const m = /^([a-z]):[\\/](.*)$/i.exec(path);
	return m ? `/mnt/${m[1].toLowerCase()}/${slashes(m[2])}` : null;
}

/**
 * What to guard for a command that runs inside a WSL distro: each Windows
 * directory also under its `/mnt/<drive>/…` spelling, and no home to expand,
 * since `~` there is the distro's Linux home, not the Windows one.
 */
export function wslTargets(targets: ProtectedTargets): ProtectedTargets {
	const paths = targets.paths.flatMap((p) => {
		const mount = wslMountPath(p.path);
		return mount ? [p, { ...p, path: mount }] : [p];
	});
	return { ...targets, home: '', paths };
}

/**
 * The command with the home-directory spellings a shell would expand,
 * expanded; Windows' `APPDATA` and `LOCALAPPDATA` too, at their usual places
 * under the home, where Haruspex keeps its data.
 */
function expandHome(command: string, home: string): string {
	if (!home) return command;
	const h = home.replace(/[\\/]+$/, '');
	return command
		.replace(/(^|[\s'"=:(])~(?=[\\/])/g, (_m, pre: string) => pre + h)
		.replace(/\$\{HOME\}|\$HOME\b/g, h)
		.replace(/%USERPROFILE%|\$\{?env:USERPROFILE\b\}?/gi, h)
		.replace(/%APPDATA%|\$\{?env:APPDATA\b\}?/gi, `${h}\\AppData\\Roaming`)
		.replace(/%LOCALAPPDATA%|\$\{?env:LOCALAPPDATA\b\}?/gi, `${h}\\AppData\\Local`);
}

/**
 * `git credential` or a `git-credential-*` helper: they print a password
 * without naming the file it is in. Git's own options may come between the
 * two words; a setting such as `credential.helper` and a commit message are
 * something else. The same pattern is in core's `boundary.rs`.
 */
const GIT_CREDENTIAL = new RegExp(
	/(?:^|[\s|&;`(/\\'"])git(?:\.exe)?['"]?/.source +
		/(?:(?:\s+(?:-c|--git-dir|--work-tree|--namespace|--config-env)\s+(?:"[^"]*"|'[^']*'|\S)+)|(?:\s+--?[a-z](?:"[^"]*"|'[^']*'|[^\s'"])*))*/
			.source +
		/(?:\s+|-)["']?credential(?:-[\w-]+)?(?:\.exe)?(?:[\s|&;`)<>'"]|$)/.source,
	'i'
);

const LOOPBACK_PORT =
	/(?:\blocalhost|\b127\.0\.0\.1|\b0\.0\.0\.0|\[::1\])(?::(\d{2,5})|\s+(\d{2,5})\b)/gi;

export function checkBoundary(
	command: string,
	targets: ProtectedTargets,
	root: string | null
): BoundaryCheck {
	const reasons: string[] = [];
	const cmd = withoutScratch(slashes(expandHome(command, targets.home)));
	const cmdLower = cmd.toLowerCase();

	const rootN = root ? slashes(root).replace(/\/+$/, '') + '/' : null;
	const guarded = targets.paths.map(({ path, label }) => {
		let p = slashes(path).replace(/\/+$/, '') + '/';
		const windows = isWindowsPath(p);
		if (windows) p = p.toLowerCase();
		const r = rootN && windows ? rootN.toLowerCase() : rootN;
		return { p, r, windows, label };
	});
	// The user may run a coding job on Haruspex's own repo: then the run's
	// root lies inside a protected directory (the source tree).
	const ownTree = guarded.some(({ p, r }) => r?.startsWith(p));

	for (const { p, r, windows, label } of guarded) {
		const haystack = windows ? cmdLower : cmd;
		// A protected directory that contains the root is the project itself,
		// and so is one inside the root when the root is Haruspex's own tree
		// (its build output). A root that is merely an ancestor, such as the
		// home directory, exempts nothing.
		if (r && (r.startsWith(p) || (ownTree && p.startsWith(r)))) continue;
		const bare = p.slice(0, -1);
		if (haystack.includes(p) || new RegExp(`${escape(bare)}(?=[\\s'"]|$)`).test(haystack)) {
			reasons.push(`touches Haruspex's ${label}`);
		}
	}

	if (GIT_CREDENTIAL.test(command)) reasons.push("reads git's saved passwords");

	const protectedPorts = new Map(targets.ports.map((p) => [p.port, p.label]));
	for (const m of command.matchAll(LOOPBACK_PORT)) {
		const port = Number(m[1] ?? m[2]);
		const label = protectedPorts.get(port);
		if (label) reasons.push(`calls Haruspex's ${label} (port ${port})`);
	}

	const unique = [...new Set(reasons)];
	return { matched: unique.length > 0, reasons: unique };
}

/**
 * `cmd` with each path into the scratch folder taken out. That folder lies in
 * Haruspex's cache directory, but it is the model's own (`scratch.ts`): a
 * `git commit -F` of a message written there is no reach into Haruspex. A
 * command with a `..` anywhere keeps them all, since a quoted path with a
 * space in it could climb back out past where the match stops.
 */
function withoutScratch(cmd: string): string {
	const root = scratchRoot();
	if (!root || /(^|\/)\.\.(\/|[\s'"]|$)/.test(cmd)) return cmd;
	const r = slashes(root).replace(/\/+$/, '') + '/';
	const flags = isWindowsPath(r) ? 'gi' : 'g';
	return cmd.replace(new RegExp(`${escape(r)}[^\\s'"]*`, flags), ' ');
}

function escape(s: string): string {
	return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

/** A ComfyUI address's port when it runs on this machine: it's Haruspex's to guard. */
function localPort(url: string): ProtectedPort[] {
	if (!url.trim()) return [];
	try {
		const u = new URL(url.trim());
		// 0.0.0.0 is how a server bound to every interface is often written.
		if (!isLoopbackHost(u.hostname) && u.hostname !== '0.0.0.0') return [];
		const port = Number(u.port || (u.protocol === 'https:' ? 443 : 80));
		return [{ port, label: 'image backend' }];
	} catch {
		return [];
	}
}

/** The ports of the ComfyUI servers Settings → Image generation names that run on this machine. */
function imageBackendPort(): ProtectedPort[] {
	const urls = new Set(
		imageEntries()
			.filter((e) => e.backend === 'comfyui')
			.map((e) => e.url)
	);
	const ports = [...urls].flatMap(localPort);
	return ports.filter((p, i) => ports.findIndex((q) => q.port === p.port) === i);
}

let memo: { key: string; targets: Promise<ProtectedTargets | null> } | null = null;

/**
 * What to guard, fetched once and kept: the directories never change while the
 * app runs. Keyed by the image backend's port, so changing it in Settings is
 * picked up. Null when the command is unavailable (a test, a browser): the
 * check then guards nothing rather than failing every command.
 */
export async function protectedTargets(
	opts: { wsl?: boolean } = {}
): Promise<ProtectedTargets | null> {
	const extra = imageBackendPort();
	const key = JSON.stringify(extra);
	if (memo?.key !== key) {
		memo = {
			key,
			targets: invoke<ProtectedTargets>('app_protected_targets', { extraPorts: extra }).catch(
				() => null
			)
		};
	}
	// A command inside a WSL distro names Windows folders as /mnt/<drive>/….
	const targets = await memo.targets;
	return targets && opts.wsl ? wslTargets(targets) : targets;
}

/** Test seam. */
export function _resetBoundary(): void {
	memo = null;
	listeners.clear();
}

export interface BoundaryRefusal {
	command: string;
	reasons: string[];
}

const listeners = new Set<(r: BoundaryRefusal) => void>();

/**
 * Hear about every command refused at the boundary until the returned function
 * is called. A coding run listens for the length of the run so its report can
 * list them; runs are serialized, so one listener sees one run's refusals.
 */
export function onBoundaryRefusal(listener: (r: BoundaryRefusal) => void): () => void {
	listeners.add(listener);
	return () => listeners.delete(listener);
}

export function reportBoundaryRefusal(r: BoundaryRefusal): void {
	for (const l of listeners) l(r);
}
