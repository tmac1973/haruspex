import { spawn } from 'node:child_process';
import { copyFileSync, mkdtempSync, rmSync, symlinkSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { clearTestBuild } from '../../e2e/app/leftovers.mjs';

const isMac = process.platform === 'darwin';

/**
 * Stand-ins for the test build: `sleep` in a folder of our own. A copy on
 * Linux, where a process is known by the file it runs. A link on macOS, where
 * it is known by the path it was launched by, and which kills a copy of
 * Apple's own binaries at once.
 */
describe.skipIf(process.platform !== 'linux' && !isMac)('clearTestBuild', () => {
	const dirs: string[] = [];
	afterEach(() => dirs.splice(0).forEach((d) => rmSync(d, { recursive: true, force: true })));

	function start(seconds: string) {
		const dir = mkdtempSync(join(tmpdir(), 'haruspex-leftover-'));
		dirs.push(dir);
		const bin = join(dir, 'sleep');
		if (isMac) symlinkSync('/bin/sleep', bin);
		else copyFileSync('/usr/bin/sleep', bin);
		const child = spawn(bin, [seconds]);
		const exited = new Promise<string | null>((r) => child.once('exit', (_c, signal) => r(signal)));
		return { dir, child, exited, up: new Promise((r) => child.once('spawn', r)) };
	}

	it('kills only what still runs from the folder', async () => {
		const ours = start('30');
		const other = start('30');
		await Promise.all([ours.up, other.up]);
		const killed = await clearTestBuild(0, ours.dir);
		expect(killed.map((p) => p.pid)).toEqual([ours.child.pid]);
		expect(await ours.exited).toBe('SIGKILL');
		expect(other.child.exitCode).toBeNull();
		other.child.kill();
		await other.exited;
	});

	it('leaves a process that ends in time alone', async () => {
		const ours = start('0.3');
		await ours.up;
		expect(await clearTestBuild(5_000, ours.dir)).toEqual([]);
		expect(await ours.exited).toBeNull();
	});
});
