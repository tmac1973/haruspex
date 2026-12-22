import { invoke } from '@tauri-apps/api/core';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const mocks = vi.hoisted(() => ({
	loadCodeSession: vi.fn(),
	folderExists: vi.fn(),
	notifyAutoFix: vi.fn(),
	logDebug: vi.fn(),
	settings: { codePrFixTries: 3 }
}));

vi.mock('#lib/code/db.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/code/db.ts')>()),
	loadCodeSession: mocks.loadCodeSession,
	folderExists: mocks.folderExists
}));
vi.mock('#lib/code/prNotify.ts', () => ({ notifyAutoFix: mocks.notifyAutoFix }));
vi.mock('#lib/debugLog.ts', async (importOriginal) =>
	(await import('#lib/testing/debugLog.ts')).mockDebugLog(importOriginal, {
		logDebug: mocks.logDebug
	})
);
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => mocks.settings
	})
);

import {
	checkSessionFolder,
	refreshSessionBackground,
	resolveWorktreeSource,
	scheduleBackgroundPoll,
	stopSessionBackground,
	takeSessionAutoFix
} from '#lib/stores/code/worktrees.ts';
import { BG_POLL_MS, type CodeSessionHost } from '#lib/stores/code/types.ts';
import type { BgProcess } from '#lib/ipc/gen/BgProcess.ts';
import type { CodeSessionPr } from '#lib/ipc/gen/CodeSessionPr.ts';
import { invokeCalls, invokeRouter } from '#lib/testing/invoke.ts';

const RUNNING = { id: 'p1', running: true } as BgProcess;
const ENDED = { id: 'p2', running: false } as BgProcess;

function host(over: Partial<Record<keyof CodeSessionHost, unknown>> = {}): CodeSessionHost {
	const h = {
		id: 'sess-1',
		root: '/w',
		wslDistro: null,
		closed: false,
		busy: false,
		folderMissing: false,
		forkedFrom: null,
		forkSource: undefined,
		background: [],
		bgTimer: null,
		pr: { takeFix: vi.fn() },
		refreshBackground: vi.fn(async () => {}),
		...over
	};
	return h as unknown as CodeSessionHost;
}

beforeEach(() => {
	vi.mocked(invoke).mockReset();
	for (const m of [mocks.loadCodeSession, mocks.folderExists, mocks.notifyAutoFix, mocks.logDebug])
		m.mockReset();
	mocks.settings.codePrFixTries = 3;
});

afterEach(() => {
	vi.useRealTimers();
});

describe('scheduleBackgroundPoll', () => {
	beforeEach(() => vi.useFakeTimers());

	it('polls again after BG_POLL_MS while a process runs', () => {
		const h = host({ background: [ENDED, RUNNING] });
		scheduleBackgroundPoll(h);
		expect(h.bgTimer).not.toBeNull();
		vi.advanceTimersByTime(BG_POLL_MS - 1);
		expect(h.refreshBackground).not.toHaveBeenCalled();
		vi.advanceTimersByTime(1);
		expect(h.refreshBackground).toHaveBeenCalledOnce();
		expect(h.bgTimer).toBeNull();
	});

	it('does not poll when nothing runs, and drops a poll already waiting', () => {
		const h = host({ background: [RUNNING] });
		scheduleBackgroundPoll(h);
		h.background = [ENDED];
		scheduleBackgroundPoll(h);
		expect(h.bgTimer).toBeNull();
		vi.advanceTimersByTime(BG_POLL_MS * 2);
		expect(h.refreshBackground).not.toHaveBeenCalled();
	});

	it('keeps one poll however often it is asked', () => {
		const h = host({ background: [RUNNING] });
		scheduleBackgroundPoll(h);
		scheduleBackgroundPoll(h);
		scheduleBackgroundPoll(h);
		vi.advanceTimersByTime(BG_POLL_MS);
		expect(h.refreshBackground).toHaveBeenCalledOnce();
	});

	it('stops polling once the session is closed', () => {
		const h = host({ background: [RUNNING] });
		scheduleBackgroundPoll(h);
		h.closed = true;
		scheduleBackgroundPoll(h);
		vi.advanceTimersByTime(BG_POLL_MS);
		expect(h.refreshBackground).not.toHaveBeenCalled();
	});
});

describe('refreshSessionBackground', () => {
	beforeEach(() => vi.useFakeTimers());

	it('takes the processes core reports and polls while one runs', async () => {
		vi.mocked(invoke).mockImplementation(invokeRouter({ code_bg_status: [RUNNING] }));
		const h = host();
		await refreshSessionBackground(h);
		expect(invokeCalls(vi.mocked(invoke), 'code_bg_status')).toEqual([{ owner: 'sess-1' }]);
		expect(h.background).toEqual([RUNNING]);
		expect(h.bgTimer).not.toBeNull();
	});

	it('keeps what it had, and still polls, when core cannot say', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				code_bg_status: () => {
					throw new Error('core is gone');
				}
			})
		);
		const h = host({ background: [RUNNING] });
		await refreshSessionBackground(h);
		expect(h.background).toEqual([RUNNING]);
		expect(mocks.logDebug).toHaveBeenCalledWith(
			'code',
			'background status failed',
			expect.objectContaining({ id: 'sess-1', error: 'core is gone' })
		);
		expect(h.bgTimer).not.toBeNull();
	});

	it('asks nothing for a closed session', async () => {
		const h = host({ closed: true });
		await refreshSessionBackground(h);
		expect(invoke).not.toHaveBeenCalled();
	});
});

describe('stopSessionBackground', () => {
	it('refreshes the list even when the stop fails', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				code_bg_stop: () => {
					throw new Error('no such process');
				}
			})
		);
		const h = host();
		await expect(stopSessionBackground(h, 'p1')).rejects.toThrow('no such process');
		expect(invokeCalls(vi.mocked(invoke), 'code_bg_stop')).toEqual([{ id: 'p1' }]);
		expect(h.refreshBackground).toHaveBeenCalledOnce();
	});
});

describe('resolveWorktreeSource', () => {
	it('is null for a session that is not a fork, without asking', async () => {
		expect(await resolveWorktreeSource(host())).toBeNull();
		expect(mocks.loadCodeSession).not.toHaveBeenCalled();
	});

	it("is the source session's folder, read once", async () => {
		mocks.loadCodeSession.mockResolvedValue({ root: '/src' });
		const h = host({ forkedFrom: 'sess-0', root: '/w/.worktrees/x' });
		expect(await resolveWorktreeSource(h)).toBe('/src');
		expect(await resolveWorktreeSource(h)).toBe('/src');
		expect(mocks.loadCodeSession).toHaveBeenCalledOnce();
		expect(mocks.loadCodeSession).toHaveBeenCalledWith('sess-0');
	});

	it('is null for a fork in the same folder', async () => {
		mocks.loadCodeSession.mockResolvedValue({ root: '/w' });
		expect(await resolveWorktreeSource(host({ forkedFrom: 'sess-0' }))).toBeNull();
	});

	it('is null, and stays so, when the source session is gone', async () => {
		mocks.loadCodeSession.mockRejectedValue(new Error('not found'));
		const h = host({ forkedFrom: 'sess-0' });
		expect(await resolveWorktreeSource(h)).toBeNull();
		expect(await resolveWorktreeSource(h)).toBeNull();
		expect(mocks.loadCodeSession).toHaveBeenCalledOnce();
	});
});

describe('takeSessionAutoFix', () => {
	const row = { session_id: 'sess-1', number: 7 } as unknown as CodeSessionPr;

	it("opens a turn with Auto-fix's message, within Settings' tries", async () => {
		mocks.settings.codePrFixTries = 5;
		const h = host();
		vi.mocked(h.pr.takeFix).mockResolvedValue({ kind: 'run', message: 'CI failed: fix it' });
		expect(await takeSessionAutoFix(h, row)).toBe('CI failed: fix it');
		expect(h.pr.takeFix).toHaveBeenCalledWith(5);
		expect(mocks.notifyAutoFix).not.toHaveBeenCalled();
	});

	it('tells the user when Auto-fix gives up, and opens no turn', async () => {
		const h = host();
		vi.mocked(h.pr.takeFix).mockResolvedValue({ kind: 'gave_up', note: 'Out of tries.' });
		expect(await takeSessionAutoFix(h, row)).toBeNull();
		expect(mocks.notifyAutoFix).toHaveBeenCalledWith(row, 'Out of tries.');
	});

	it('opens no turn when there is nothing to fix', async () => {
		const h = host();
		vi.mocked(h.pr.takeFix).mockResolvedValue({ kind: 'nothing' });
		expect(await takeSessionAutoFix(h, row)).toBeNull();
		expect(mocks.notifyAutoFix).not.toHaveBeenCalled();
	});
});

describe('checkSessionFolder', () => {
	it('marks the folder missing when it is gone', async () => {
		mocks.folderExists.mockResolvedValue(false);
		const h = host();
		expect(await checkSessionFolder(h)).toBe(false);
		expect(h.folderMissing).toBe(true);
		expect(mocks.folderExists).toHaveBeenCalledWith('/w', null);
	});

	it('does not look while a turn runs', async () => {
		const h = host({ busy: true, folderMissing: true });
		expect(await checkSessionFolder(h)).toBe(false);
		expect(mocks.folderExists).not.toHaveBeenCalled();
	});

	it('leaves the mark alone when the session moved while it looked', async () => {
		const h = host();
		mocks.folderExists.mockImplementation(async () => {
			h.root = '/elsewhere';
			return false;
		});
		expect(await checkSessionFolder(h)).toBe(false);
		expect(h.folderMissing).toBe(false);
	});
});
