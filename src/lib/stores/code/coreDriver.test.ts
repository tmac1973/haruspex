import { beforeEach, describe, expect, it, vi } from 'vitest';

const mocks = vi.hoisted(() => ({
	shell_send_turn: vi.fn(),
	shell_cancel_turn: vi.fn(),
	code_send_turn: vi.fn(),
	code_steer_turn: vi.fn(),
	code_cancel_turn: vi.fn(),
	code_cancel_subtask: vi.fn(),
	code_session_load: vi.fn()
}));

vi.mock('#lib/ipc/rpc.ts', () => ({
	rpc: {
		shell_send_turn: mocks.shell_send_turn,
		shell_cancel_turn: mocks.shell_cancel_turn,
		code_send_turn: mocks.code_send_turn,
		code_steer_turn: mocks.code_steer_turn,
		code_cancel_turn: mocks.code_cancel_turn,
		code_cancel_subtask: mocks.code_cancel_subtask,
		code_session_load: mocks.code_session_load
	}
}));

import { CoreShellCodeDriver } from '#lib/stores/code/coreDriver.ts';
import { __emitCoreEventForTest } from '#lib/stores/coreEventBridge.svelte.ts';

describe('CoreShellCodeDriver', () => {
	beforeEach(() => {
		for (const fn of Object.values(mocks)) fn.mockReset();
	});

	it('streams shell turns, cancels them, and handles turnError', async () => {
		mocks.shell_send_turn.mockResolvedValueOnce({ sessionId: 'sh-1', turnId: 't-sh' });
		mocks.shell_cancel_turn.mockResolvedValueOnce(true);

		const driver = new CoreShellCodeDriver({ onStateChange: () => {} });
		driver.start();

		const tid = await driver.sendShellTurn({
			sessionId: 'sh-1',
			content: 'list files',
			cwd: '/tmp',
			osName: 'linux',
			shellKind: 'bash',
			fullAccess: false,
			terminalState: null
		});
		expect(tid).toBe('t-sh');

		__emitCoreEventForTest({
			type: 'tokenDelta',
			session_id: 'sh-1',
			turn_id: 't-sh',
			delta: 'ls -la',
			provisional: false
		});
		expect(driver.getState('sh-1').streamingText).toBe('ls -la');

		expect(await driver.cancelShellTurn('sh-1')).toBe(true);
		__emitCoreEventForTest({
			type: 'turnError',
			session_id: 'sh-1',
			turn_id: 't-sh',
			message: 'cancelled'
		});
		expect(driver.getState('sh-1').busy).toBe(false);
		expect(driver.getState('sh-1').error).toBe('cancelled');
		driver.stop();
	});

	it('dispatches code turns, steering, subtask cancel, and reloads on TurnComplete/Resync', async () => {
		mocks.code_send_turn.mockResolvedValueOnce({ sessionId: 'code-1', turnId: 't-c1' });
		mocks.code_steer_turn.mockResolvedValueOnce(true);
		mocks.code_cancel_subtask.mockResolvedValueOnce(true);
		mocks.code_session_load.mockResolvedValue({ id: 'code-1', title: 'Fix bug' });

		const reloads: string[] = [];
		const driver = new CoreShellCodeDriver({
			onStateChange: () => {},
			onReloadCodeSession: (id) => reloads.push(id)
		});
		driver.start();

		await driver.sendCodeTurn({
			sessionId: 'code-1',
			repoRoot: '/repo',
			content: 'fix tests',
			readOnly: false
		});
		expect(await driver.steerCodeTurn('code-1', 'keep it minimal')).toBe(true);
		expect(await driver.cancelCodeSubtask('sub-1')).toBe(true);

		__emitCoreEventForTest({
			type: 'turnComplete',
			session_id: 'code-1',
			turn_id: 't-c1',
			stop_reason: 'stop'
		});
		await Promise.resolve();
		expect(reloads).toEqual(['code-1']);

		__emitCoreEventForTest({ type: 'resyncRequired', last_seq: 10 });
		await Promise.resolve();
		expect(reloads).toEqual(['code-1', 'code-1']);
		driver.stop();
	});
});
