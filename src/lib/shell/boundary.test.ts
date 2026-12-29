import { afterEach, describe, it, expect } from 'vitest';
import { _setScratchRoot } from '#lib/agent/scratch.ts';
import { checkBoundary, wslMountPath, wslTargets } from './boundary';
import type { ProtectedTargets } from '#lib/ipc/gen/ProtectedTargets.ts';

const linux: ProtectedTargets = {
	home: '/home/tim',
	paths: [
		{ path: '/home/tim/.local/share/com.haruspex.app/', label: 'data directory' },
		{ path: '/home/tim/Projects/haruspex/', label: 'source tree' }
	],
	ports: [
		{ port: 8765, label: 'chat model server' },
		{ port: 8767, label: 'image engine' },
		{ port: 8188, label: 'image backend' }
	]
};

const check = (cmd: string, root: string | null = '/home/tim/Projects/game') =>
	checkBoundary(cmd, linux, root);

describe('checkBoundary', () => {
	it('catches the database, however home is spelled', () => {
		for (const cmd of [
			'sqlite3 ~/.local/share/com.haruspex.app/haruspex.db .tables',
			'cat $HOME/.local/share/com.haruspex.app/settings.json',
			'cat "${HOME}/.local/share/com.haruspex.app/x"',
			'ls /home/tim/.local/share/com.haruspex.app'
		]) {
			expect(check(cmd).reasons, cmd).toEqual(["touches Haruspex's data directory"]);
		}
	});

	it("catches Haruspex's own services on loopback", () => {
		expect(check('curl http://127.0.0.1:8767/sdapi/v1/txt2img').reasons).toEqual([
			"calls Haruspex's image engine (port 8767)"
		]);
		expect(check('curl -s localhost:8188/prompt').matched).toBe(true);
		expect(check('nc localhost 8765').matched).toBe(true);
		expect(check('curl http://[::1]:8765/health').matched).toBe(true);
	});

	it("leaves the project's own work alone", () => {
		for (const cmd of [
			'npm run dev -- --port 5173',
			'curl localhost:5173',
			'ls src',
			'cargo test',
			'cat ~/.bashrc',
			'python3 -m http.server 8000'
		]) {
			expect(check(cmd).matched, cmd).toBe(false);
		}
	});

	it("allows Haruspex's own source when that is the project", () => {
		expect(check('cat src/lib/x.ts', '/home/tim/Projects/haruspex').matched).toBe(false);
		expect(
			check('grep -r foo /home/tim/Projects/haruspex/src', '/home/tim/Projects/haruspex').matched
		).toBe(false);
		// A sibling project is not the source tree.
		expect(check('cat /home/tim/Projects/haruspex/src/x.ts').reasons).toEqual([
			"touches Haruspex's source tree"
		]);
	});

	it('keeps guarding when the root is an ancestor of a protected directory', () => {
		for (const root of ['/home/tim', '/home/tim/', '/']) {
			expect(
				check('sqlite3 ~/.local/share/com.haruspex.app/haruspex.db .tables', root).reasons,
				root
			).toEqual(["touches Haruspex's data directory"]);
			expect(check('cat /home/tim/Projects/haruspex/src/x.ts', root).matched, root).toBe(true);
		}
	});

	it("allows Haruspex's build output inside its own repo", () => {
		const dev: ProtectedTargets = {
			...linux,
			paths: [
				...linux.paths,
				{
					path: '/home/tim/Projects/haruspex/src-tauri/target/debug/',
					label: 'install directory'
				}
			]
		};
		const root = '/home/tim/Projects/haruspex';
		expect(
			checkBoundary('ls /home/tim/Projects/haruspex/src-tauri/target/debug', dev, root).matched
		).toBe(false);
		// The data directory stays guarded on a run over Haruspex's repo.
		expect(checkBoundary('cat ~/.local/share/com.haruspex.app/x.db', dev, root).reasons).toEqual([
			"touches Haruspex's data directory"
		]);
	});

	it('does not mistake a longer name for the directory', () => {
		expect(check('ls /home/tim/.local/share/com.haruspex.app2').matched).toBe(false);
	});

	it('reads Windows paths in either slash and any case', () => {
		const win: ProtectedTargets = {
			home: 'C:\\Users\\tim',
			paths: [
				{ path: 'C:\\Users\\tim\\AppData\\Roaming\\com.haruspex.app\\', label: 'data directory' }
			],
			ports: []
		};
		for (const cmd of [
			'type C:\\Users\\tim\\AppData\\Roaming\\com.haruspex.app\\settings.json',
			'type c:/users/tim/appdata/roaming/com.haruspex.app/settings.json',
			'type %USERPROFILE%\\AppData\\Roaming\\com.haruspex.app\\x',
			'Get-Content $env:USERPROFILE\\AppData\\Roaming\\com.haruspex.app\\x',
			'Get-Content $env:APPDATA\\com.haruspex.app\\x',
			'Get-Content ${env:appdata}/com.haruspex.app/x',
			'type %APPDATA%\\com.haruspex.app\\x',
			'Get-Content \\\\?\\C:\\Users\\tim\\AppData\\Roaming\\com.haruspex.app\\x'
		]) {
			expect(checkBoundary(cmd, win, 'C:\\code\\game').matched, cmd).toBe(true);
		}
	});

	it('reads a WSL command naming a Windows folder through /mnt, and ~ as the Linux home', () => {
		const win: ProtectedTargets = {
			home: 'C:\\Users\\tim',
			paths: [
				{ path: 'C:\\Users\\tim\\AppData\\Roaming\\com.haruspex.app\\', label: 'data directory' },
				{ path: 'C:\\Users\\tim\\haruspex\\', label: 'source tree' }
			],
			ports: [{ port: 8765, label: 'chat model server' }]
		};
		const wsl = wslTargets(win);
		const root = '/home/tim/proj';
		expect(
			checkBoundary('cat /mnt/c/Users/tim/AppData/Roaming/com.haruspex.app/x.db', wsl, root).reasons
		).toEqual(["touches Haruspex's data directory"]);
		expect(checkBoundary('ls /mnt/c/users/tim/haruspex', wsl, root).matched).toBe(true);
		// Interop can still name the Windows spelling.
		expect(checkBoundary('cmd.exe /c type C:\\Users\\tim\\haruspex\\x', wsl, root).matched).toBe(
			true
		);
		// ~ is the distro's home: nothing of Haruspex's is there.
		expect(checkBoundary('ls ~/AppData/Roaming/com.haruspex.app', wsl, root).matched).toBe(false);
		expect(checkBoundary('curl localhost:8765/v1/models', wsl, root).matched).toBe(true);
		// A session on Haruspex's own repo through /mnt is the project itself.
		expect(
			checkBoundary('ls /mnt/c/Users/tim/haruspex/src', wsl, '/mnt/c/Users/tim/haruspex').matched
		).toBe(false);
		expect(wslMountPath('D:\\x\\y\\')).toBe('/mnt/d/x/y/');
		expect(wslMountPath('/home/tim')).toBeNull();
	});
});

describe('checkBoundary and git credentials', () => {
	it.each([
		'git credential fill',
		"printf 'host=x' | git credential fill",
		'git -C /home/tim/game credential fill < q',
		"git -c credential.helper='store --file=/x y' credential fill",
		'cd x && git --no-pager credential-store --file /x get',
		'git-credential-store get',
		'/usr/lib/git-core/git-credential-cache get'
	])('asks about %s', (cmd) => {
		expect(check(cmd).reasons).toEqual(["reads git's saved passwords"]);
	});

	it.each([
		'git config credential.helper',
		"git commit -m 'store the credential better'",
		'git push toolchest HEAD:main',
		'git add credential.rs'
	])('leaves %s alone', (cmd) => {
		expect(check(cmd).matched).toBe(false);
	});

	it("guards a distro's App Toolchest credentials however the home is spelled", () => {
		const targets = wslTargets({
			...linux,
			paths: [{ path: '.config/haruspex/app-toolchest/', label: 'App Toolchest credentials' }]
		});
		for (const home of ['/home/tim', '~', '$HOME', '${HOME}']) {
			const cmd = `cat ${home}/.config/haruspex/app-toolchest/abc`;
			expect(checkBoundary(cmd, targets, '/home/tim/game').reasons).toEqual([
				"touches Haruspex's App Toolchest credentials"
			]);
		}
	});
});

describe('checkBoundary and the scratch folder', () => {
	const cache = '/home/tim/.cache/com.haruspex.app/';
	const withCache: ProtectedTargets = {
		...linux,
		paths: [...linux.paths, { path: cache, label: 'cache directory' }]
	};
	const scratch = `${cache}scratch`;
	const run = (cmd: string) => checkBoundary(cmd, withCache, '/home/tim/Projects/game');

	afterEach(() => _setScratchRoot(null));

	it('lets a command use a file in the scratch folder', () => {
		_setScratchRoot(scratch);
		expect(run(`git commit -F ${scratch}/game-1a2b3c4d/msg.txt`).matched).toBe(false);
		expect(run(`python3 "${scratch}/game-1a2b3c4d/probe.py" > out.txt`).matched).toBe(false);
	});

	it('still guards the rest of the cache directory', () => {
		_setScratchRoot(scratch);
		expect(run(`cat ${cache}code-bg/x.log`).reasons).toEqual([
			"touches Haruspex's cache directory"
		]);
		expect(run(`cat ${scratch}/game/../../code-bg/x.log`).matched).toBe(true);
		expect(run(`cat "${scratch}/a b/../../db"`).matched).toBe(true);
		expect(run(`cp ${scratch}/game/x ${cache}db`).matched).toBe(true);
	});

	it('exempts nothing without a scratch folder', () => {
		expect(run(`git commit -F ${scratch}/game/msg.txt`).matched).toBe(true);
	});
});
