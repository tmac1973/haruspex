import { beforeEach, describe, expect, it, vi } from 'vitest';

const mocks = vi.hoisted(() => ({
	core_run_python: vi.fn(),
	core_reset_python: vi.fn()
}));

vi.mock('#lib/ipc/rpc.ts', () => ({
	rpc: {
		core_run_python: mocks.core_run_python,
		core_reset_python: mocks.core_reset_python
	}
}));

import { jobSandboxId, resetSandbox, runPython } from '#lib/sandbox/sandbox.ts';

describe('host-side python sandbox facade', () => {
	beforeEach(() => {
		mocks.core_run_python.mockReset();
		mocks.core_reset_python.mockReset();
	});

	it('delegates runPython to rpc.core_run_python and maps ToolResult', async () => {
		mocks.core_run_python.mockResolvedValueOnce({
			ok: true,
			stdout: '42\n',
			stderr: '',
			exitCode: 0,
			createdFiles: ['/tmp/chart.png'],
			imageDataUrls: ['data:image/png;base64,iVBORw0KGgo=']
		});
		const onOutput = vi.fn();
		const res = await runPython('chat-1', 'print(42)', { timeoutMs: 5000, onOutput });
		expect(mocks.core_run_python).toHaveBeenCalledWith({
			sessionId: 'chat-1',
			code: 'print(42)',
			workdir: null,
			timeoutSecs: 5,
			allowNetwork: false
		});
		expect(res.error).toBeNull();
		expect(res.stdout).toBe('42\n');
		expect(res.notes[0]).toContain('/tmp/chart.png');
		// The pictures the run saved come back as image artifacts.
		expect(res.artifactsList).toEqual([
			{ kind: 'image', mime: 'image/png', dataUrl: 'data:image/png;base64,iVBORw0KGgo=' }
		]);
		expect(res.artifacts).toBe(1);
		expect(onOutput).toHaveBeenCalledWith('42\n');
	});

	it('delegates resetSandbox to rpc.core_reset_python', async () => {
		mocks.core_reset_python.mockResolvedValueOnce(undefined);
		await resetSandbox(jobSandboxId(7));
		expect(mocks.core_reset_python).toHaveBeenCalledWith({ sessionId: 'job:7' });
	});
});
