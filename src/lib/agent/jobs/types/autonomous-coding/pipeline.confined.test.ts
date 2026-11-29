import { invoke } from '@tauri-apps/api/core';
import { describe, it, expect, vi, beforeEach } from 'vitest';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);
vi.mock('#lib/notify.ts', () => ({ notify: vi.fn(async () => {}) }));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: { codeSubtasks: 'on', shellSelection: null, commandMemoryLimitPercent: 80 }
	})
);

import { runAutonomousCodingPipeline } from './pipeline';
import { confinedAllowlist } from './confine';
import { fakeRun, type FakeRunOptions } from './pipeline.fixtures';

/**
 * A confined run (`confined: true`, set by a GitHub request's fix): every
 * turn loses the web and subtasks and gets the sandbox, the runner's own git
 * runs sandboxed, and the run refuses to start where the sandbox can't work.
 */

/** Run the pipeline with the sandbox probe answering `probe`. */
async function run(opts: FakeRunOptions, probe: unknown = { available: true, reason: null }) {
	const mock = vi.mocked(invoke);
	const r = fakeRun(mock, opts);
	const route = mock.getMockImplementation()!;
	mock.mockImplementation(async (cmd, args) =>
		cmd === 'command_sandbox_probe' ? probe : route(cmd, args)
	);
	await runAutonomousCodingPipeline(r.ctx);
	return r;
}

/** The `sandbox` argument of every `run_command_capture` the runner made. */
function commandSandboxes(): unknown[] {
	return vi
		.mocked(invoke)
		.mock.calls.filter(([cmd]) => cmd === 'run_command_capture')
		.map(([, args]) => (args as { sandbox?: unknown }).sandbox);
}

beforeEach(() => {
	vi.mocked(invoke).mockReset();
});

describe('a confined run', () => {
	it('gives every turn the sandbox and no web or subtask tools', async () => {
		const r = await run({ config: { confined: true } });
		expect(r.result).toEqual({ status: 'succeeded', error: null });
		expect(r.turns.length).toBeGreaterThan(0);
		for (const t of r.turns) {
			expect(t.shellSandbox).toBe('NoNetwork');
			const tools = [...(t.toolAllowlist ?? [])];
			expect(tools).toContain('haruspex_docs');
			for (const gone of ['web_search', 'research_url', 'fetch_url', 'delegate']) {
				expect(tools).not.toContain(gone);
			}
		}
		// The coding turns still have what they code with.
		const phase = r.turnsOf('loop.phase')[0];
		expect(phase.toolAllowlist).toEqual(
			expect.arrayContaining([
				'fs_write_text',
				'fs_edit_text',
				'run_command',
				'submit_phase_result'
			])
		);
	});

	it('runs its git and verification commands in the sandbox', async () => {
		await run({ config: { confined: true } });
		const sandboxes = commandSandboxes();
		expect(sandboxes.length).toBeGreaterThan(0);
		expect(sandboxes.every((s) => s === 'NoNetwork')).toBe(true);
	});

	it('commits unsigned whatever the signing fallback says', async () => {
		const r = await run({ config: { confined: true, signing_fallback: 'skip' }, signFails: true });
		expect(r.result?.status).toBe('succeeded');
		expect(r.commits.length).toBeGreaterThan(0);
	});

	it("refuses to start where the sandbox doesn't work", async () => {
		const r = await run(
			{ config: { confined: true } },
			{ available: false, reason: 'user namespaces are off' }
		);
		expect(r.result).toEqual({
			status: 'failed',
			error: 'Network sandbox unavailable: user namespaces are off'
		});
		expect(r.turns).toEqual([]);
		expect(commandSandboxes()).toEqual([]);
	});
});

describe('an unconfined run', () => {
	it('is as it was: no sandbox, and the web and subtasks where a stage lists them', async () => {
		const r = await run({}, { available: false, reason: 'never asked' });
		expect(r.result?.status).toBe('succeeded');
		for (const t of r.turns) expect(t.shellSandbox).toBeUndefined();
		const phase = r.turnsOf('loop.phase')[0];
		expect(phase.toolAllowlist).toEqual(expect.arrayContaining(['web_search', 'delegate']));
		expect(commandSandboxes().every((s) => s === null)).toBe(true);
		expect(vi.mocked(invoke).mock.calls.some(([c]) => c === 'command_sandbox_probe')).toBe(false);
	});
});

describe('confinedAllowlist', () => {
	it('keeps the project and stage tools, adds haruspex_docs, and drops the rest', () => {
		expect(
			confinedAllowlist([
				'fs_read_text',
				'web_search',
				'mcp__github__get_issue',
				'submit_preflight'
			])
		).toEqual(['fs_read_text', 'submit_preflight', 'haruspex_docs']);
	});

	it('gives a turn with no list the project tools, not every tool', () => {
		const tools = confinedAllowlist(undefined);
		expect(tools).toContain('run_command');
		expect(tools).toContain('haruspex_docs');
		expect(tools).not.toContain('web_search');
	});
});
