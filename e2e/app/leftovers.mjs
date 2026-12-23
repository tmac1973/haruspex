/** Test-build processes that outlived the run that started them (Linux and macOS). */
import { execFileSync } from 'node:child_process';
import { readdirSync, readlinkSync } from 'node:fs';
import { BIN_DIR } from './paths.mjs';

/**
 * The app and its stub sidecars still running from `dir`, by executable path,
 * so only ever the test build's and never the user's Haruspex.
 */
export function testBuildProcesses(dir = BIN_DIR) {
	if (process.platform === 'darwin') {
		// comm is the whole path a process was launched by, spaces and all.
		return execFileSync('ps', ['-axwwo', 'pid=,comm='], { encoding: 'utf8' })
			.split('\n')
			.map((line) => /^\s*(\d+)\s+(.*)$/.exec(line))
			.filter((m) => m?.[2].startsWith(dir + '/'))
			.map((m) => ({ pid: Number(m[1]), exe: m[2] }));
	}
	if (process.platform !== 'linux') return [];
	const found = [];
	for (const pid of readdirSync('/proc').filter((p) => /^\d+$/.test(p))) {
		try {
			const exe = readlinkSync(`/proc/${pid}/exe`);
			if (exe.startsWith(dir + '/')) found.push({ pid: Number(pid), exe });
		} catch {
			// not ours to read, or gone
		}
	}
	return found;
}

/** Kill every test-build process still running; returns the ones it killed. */
export function killTestBuild(dir = BIN_DIR) {
	return testBuildProcesses(dir).filter(({ pid }) => {
		try {
			process.kill(pid, 'SIGKILL');
			return true;
		} catch {
			return false;
		}
	});
}

/**
 * Give the test build `ms` to exit by itself, then kill what is left. An app
 * that stays holds the single-instance lock: every later launch hands over to
 * it and exits, and no WebDriver session can start (#2058). Returns the
 * processes it had to kill.
 */
export async function clearTestBuild(ms, dir = BIN_DIR) {
	const end = Date.now() + ms;
	while (testBuildProcesses(dir).length > 0) {
		if (Date.now() >= end) return killTestBuild(dir);
		await new Promise((r) => setTimeout(r, 100));
	}
	return [];
}
