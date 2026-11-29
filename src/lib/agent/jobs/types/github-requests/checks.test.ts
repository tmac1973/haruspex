import { invoke } from '@tauri-apps/api/core';
import { beforeEach, describe, expect, it, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('#lib/shell/memoryLimit.ts', () => ({ commandMemoryLimitPercent: () => 50 }));

import { checksBlock, CHECKS_TIMEOUT_SECS, outputTail, runChecks, TAIL_LINES } from './checks';

const result = (over: object = {}) => ({
	stdout: '',
	stderr: '',
	exit_code: 0,
	killed: false,
	...over
});

beforeEach(() => vi.mocked(invoke).mockReset());

describe('fix checks', () => {
	it("reads the plan's Checks block", () => {
		const plan = '# Phase 01 — X\n\n## Checks\n\n```sh\nnpm ci --offline\nnpm test\n```\n';
		expect(checksBlock(plan)).toBe('npm ci --offline\nnpm test');
		expect(checksBlock('# Phase 01 — X\n\n## Checks\n\nnpm test\n')).toBeNull();
		expect(checksBlock('# Phase 01 — X\n\n## Checks\n\n```sh\n\n```\n')).toBeNull();
		expect(checksBlock('# Phase 01 — X')).toBeNull();
	});

	it('runs the block as one sh -e script, network off, with the long timeout', async () => {
		vi.mocked(invoke).mockResolvedValue(result());
		expect(await runChecks('/wt', "cd app\necho 'hi'")).toEqual({ ok: true });
		expect(invoke).toHaveBeenCalledWith(
			'run_command_capture',
			expect.objectContaining({
				command: `sh -e -c 'cd app\necho '\\''hi'\\'''`,
				cwd: '/wt',
				sandbox: 'NoNetwork',
				timeoutSecs: CHECKS_TIMEOUT_SECS,
				memoryLimitPercent: 50
			})
		);
	});

	it('gives the output tail when a check fails', async () => {
		const lines = Array.from({ length: 60 }, (_, i) => `line ${i}`).join('\n');
		vi.mocked(invoke).mockResolvedValue(result({ exit_code: 1, stdout: lines, stderr: 'boom' }));
		const r = await runChecks('/wt', 'npm test');
		expect(r.ok).toBe(false);
		const tail = (r as { tail: string }).tail.split('\n');
		expect(tail).toHaveLength(TAIL_LINES);
		expect(tail.at(-1)).toBe('boom');
	});

	it('says when the checks ran out of time', async () => {
		vi.mocked(invoke).mockResolvedValue(result({ exit_code: null, killed: true }));
		const r = await runChecks('/wt', 'npm test');
		expect(r).toEqual({ ok: false, tail: 'Stopped after 30 minutes.' });
	});

	it('joins stdout and stderr for the tail', () => {
		expect(outputTail({ stdout: 'a\n', stderr: 'b\n' })).toBe('a\nb');
	});
});
