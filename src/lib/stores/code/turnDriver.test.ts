import { invoke } from '@tauri-apps/api/core';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { CodeTurnResult } from '#lib/stores/code/coreOutcome.ts';

const mocks = vi.hoisted(() => ({
	runLive: vi.fn(),
	attach: vi.fn(),
	takeNotice: vi.fn(),
	takeAutoFix: vi.fn(),
	buildCallbacks: vi.fn(),
	folderExists: vi.fn(),
	guardFinish: vi.fn(),
	peekWatches: vi.fn(),
	consumeWatches: vi.fn(),
	buildWatch: vi.fn(),
	logDebug: vi.fn()
}));

vi.mock('#lib/stores/code/coreDriver.ts', () => ({
	runLiveCoreCodeTurn: mocks.runLive,
	attachCoreCodeTurn: mocks.attach
}));
vi.mock('#lib/stores/code/worktrees.ts', () => ({
	takeSessionNotice: mocks.takeNotice,
	takeSessionAutoFix: mocks.takeAutoFix
}));
vi.mock('#lib/stores/code/turnCallbacks.ts', () => ({ buildTurnCallbacks: mocks.buildCallbacks }));
vi.mock('#lib/code/db.ts', () => ({ folderExists: mocks.folderExists }));
vi.mock('#lib/code/folders.ts', () => ({
	createWriteGuard: () => ({ finish: mocks.guardFinish })
}));
vi.mock('#lib/shell/backgroundWatch.ts', () => ({
	peekCompletedCodeWatches: mocks.peekWatches,
	consumeWatches: mocks.consumeWatches,
	buildWatchNotification: mocks.buildWatch
}));
vi.mock('#lib/stores/chat.svelte.ts', () => ({
	computeMessageStats: () => ({ tokensPerSecond: 10 })
}));
vi.mock('#lib/stores/openrouterCatalog.svelte.ts', () => ({ getOpenRouterCatalog: () => null }));
vi.mock('#lib/debugLog.ts', async (importOriginal) =>
	(await import('#lib/testing/debugLog.ts')).mockDebugLog(importOriginal, {
		logDebug: mocks.logDebug
	})
);

import {
	flushPrEventsOn,
	flushWatchNotificationsOn,
	runSessionTurn,
	sendToSession,
	sendUnheard
} from '#lib/stores/code/turnDriver.ts';
import type { CodeSessionHost } from '#lib/stores/code/types.ts';
import { CLEANUP_WAIT_MS } from '#lib/stores/code/types.ts';
import { invokeCalls, invokeRouter } from '#lib/testing/invoke.ts';
import { nextTask } from '#lib/testing/flush.ts';

type Host = CodeSessionHost & { status: string };

function host(over: Record<string, unknown> = {}): Host {
	const h = {
		id: 'sess-1',
		root: '/w',
		wslDistro: null,
		closed: false,
		status: 'idle',
		rewinding: false,
		folderMissing: false,
		pauseCheckpoint: null,
		coreTurnLive: false,
		named: false,
		nameFrom: null,
		title: '',
		remote: false,
		messages: [],
		messageSteps: {},
		messageStats: {},
		messageStops: {},
		spoken: false,
		aloud: false,
		unheard: [],
		sendUnheard(): void {
			sendUnheard(h as unknown as CodeSessionHost);
		},
		followNext: vi.fn(() => false),
		steering: [],
		steeringSent: [],
		steeringDelivered: [],
		returnedSteering: [],
		returnedImages: [],
		subtaskNotices: [],
		searchSteps: [],
		fileNotes: [],
		noticesSince: 5,
		branchSeenByAgent: 'main',
		noticesHeld: false,
		flushing: false,
		lastError: null,
		saveError: null,
		contextNotice: null,
		abortController: null,
		turnGuard: null,
		ticket: null,
		pendingCheckpoint: null,
		turnDone: null,
		cutCleanup: null,
		shellWait: null,
		git: null,
		live: { clear: vi.fn() },
		checkpointGate: { cancel: vi.fn(), resolve: vi.fn() },
		pr: { loaded: Promise.resolve(), row: null, afterTurn: vi.fn(async () => {}) },
		refreshGit: vi.fn(async () => {}),
		persist: vi.fn(async () => {}),
		refreshBackground: vi.fn(async () => {}),
		checkFolder: vi.fn(async () => true),
		flushWatchNotifications: vi.fn(async () => {}),
		get busy(): boolean {
			return this.status !== 'idle' || this.rewinding;
		},
		...over
	};
	return h as unknown as Host;
}

function answered(over: Partial<CodeTurnResult> = {}): CodeTurnResult {
	return {
		outcome: 'complete',
		added: [{ role: 'assistant', content: 'Done.' }],
		stopReason: 'complete',
		undeliveredSteering: [],
		...over
	};
}

/** Core took the turn, as the turn's `onAdmitted` callback says. */
function admit(): void {
	const [, tracking, admitted] = mocks.buildCallbacks.mock.calls.at(-1) ?? [];
	tracking.admitted = true;
	admitted();
}

/** What each turn was opened with. */
const asked = (h: Host) => h.messages.filter((m) => m.role === 'user').map((m) => m.content);
const idle = (h: Host) => vi.waitFor(() => expect(h.busy).toBe(false));

beforeEach(() => {
	vi.mocked(invoke).mockReset();
	for (const m of Object.values(mocks)) m.mockReset();
	mocks.folderExists.mockResolvedValue(true);
	mocks.takeNotice.mockResolvedValue(null);
	mocks.guardFinish.mockResolvedValue(undefined);
	mocks.peekWatches.mockReturnValue([]);
	mocks.buildCallbacks.mockReturnValue({});
	mocks.runLive.mockResolvedValue(answered());
});

describe('sendToSession', () => {
	it('sends nothing empty, and nothing to a closed session', async () => {
		await sendToSession(host(), '   ');
		await sendToSession(host({ closed: true }), 'hi');
		expect(mocks.runLive).not.toHaveBeenCalled();
	});

	it('runs a turn, names the session from it, and keeps the answer', async () => {
		const h = host();
		mocks.takeNotice.mockResolvedValue('src/a.ts changed');
		mocks.runLive.mockImplementation(async (hh: Host) => {
			expect(hh.nameFrom).toBe('fix the bug');
			expect(hh.busy).toBe(true);
			return answered();
		});
		await sendToSession(h, '  fix the bug ');
		expect(mocks.runLive.mock.calls[0][2]).toBe('src/a.ts changed');
		expect(h.messages).toEqual([
			{ role: 'user', content: 'fix the bug' },
			{ role: 'assistant', content: 'Done.' }
		]);
		expect(h.named).toBe(true);
		expect(h.nameFrom).toBeNull();
		expect(h.status).toBe('idle');
		expect(h.messageStats[1]).toBeDefined();
		expect(h.persist).toHaveBeenCalledOnce();
		expect(h.pr.afterTurn).toHaveBeenCalledOnce();
		expect(h.turnGuard).toBeNull();
	});

	it('hands the message back while the folder is missing', async () => {
		const h = host({ folderMissing: true });
		await sendToSession(h, 'hello', { images: ['data:a'] });
		expect(h.returnedSteering).toEqual(['hello']);
		expect(h.returnedImages).toEqual(['data:a']);
		expect(mocks.runLive).not.toHaveBeenCalled();
	});

	it('takes the message back when the folder is gone at the start', async () => {
		mocks.folderExists.mockResolvedValue(false);
		const h = host({ messages: [{ role: 'user', content: 'old' }] });
		await sendToSession(h, 'hello');
		expect(h.folderMissing).toBe(true);
		expect(h.messages).toEqual([{ role: 'user', content: 'old' }]);
		expect(h.returnedSteering).toEqual(['hello']);
		// It was never sent, so it never named the session.
		expect(h.named).toBe(false);
		expect(h.persist).not.toHaveBeenCalled();
		expect(mocks.runLive).not.toHaveBeenCalled();
	});

	it('takes a typed turn back, with what was queued, when stopped before core took it', async () => {
		const h = host();
		mocks.runLive.mockImplementation(async (hh: Host) => {
			hh.steering = [{ text: 'and the tests' }];
			return answered({ outcome: 'aborted', added: [] });
		});
		await sendToSession(h, 'fix it');
		expect(h.messages).toEqual([]);
		expect(h.returnedSteering).toEqual(['fix it\n\nand the tests']);
		expect(h.noticesSince).toBe(5);
		expect(h.lastError).toBeNull();
	});

	it('keeps a turn stopped after core took it, and holds notices', async () => {
		const h = host();
		mocks.runLive.mockImplementation(async () => {
			admit();
			return answered({ outcome: 'aborted', added: [] });
		});
		await sendToSession(h, 'fix it');
		expect(h.messages).toEqual([{ role: 'user', content: 'fix it' }]);
		expect(h.lastError).toBe('Stopped.');
		expect(h.noticesHeld).toBe(true);
	});

	it("shows a failed turn's error", async () => {
		const h = host();
		mocks.runLive.mockResolvedValue(answered({ outcome: 'error', error: 'No model.', added: [] }));
		await sendToSession(h, 'fix it');
		expect(h.lastError).toBe('No model.');
	});

	it('shows an error the turn threw, and still cleans up', async () => {
		const h = host();
		mocks.runLive.mockRejectedValue(new Error('core crashed'));
		await sendToSession(h, 'fix it');
		expect(h.lastError).toBe('core crashed');
		expect(mocks.guardFinish).toHaveBeenCalledOnce();
		expect(h.status).toBe('idle');
		expect(h.abortController).toBeNull();
	});

	it('hands back steering core never took', async () => {
		const h = host();
		mocks.runLive.mockImplementation(async (hh: Host) => {
			hh.steeringSent = [{ text: 'too late' }];
			return answered({ undeliveredSteering: [{ text: 'too late' }] });
		});
		await sendToSession(h, 'fix it');
		expect(h.returnedSteering).toEqual(['too late']);
	});
});

describe('steering a running turn', () => {
	it('sends it into the turn core runs', async () => {
		vi.mocked(invoke).mockImplementation(invokeRouter({ code_steer_turn: true }));
		const h = host({ status: 'running', coreTurnLive: true });
		await sendToSession(h, 'also the docs', { images: ['data:a'] });
		await nextTask();
		expect(invokeCalls(vi.mocked(invoke), 'code_steer_turn')).toEqual([
			{ sessionId: 'sess-1', message: 'also the docs', images: ['data:a'] }
		]);
		expect(h.steeringSent).toEqual([{ text: 'also the docs', images: ['data:a'] }]);
		expect(h.returnedSteering).toEqual([]);
	});

	it('tells core which words were said over the reply', async () => {
		vi.mocked(invoke).mockImplementation(invokeRouter({ code_steer_turn: true }));
		const h = host({ status: 'running', coreTurnLive: true });
		await sendToSession(h, 'how many tests', { spoken: true, interrupts: true });
		await nextTask();
		expect(invokeCalls(vi.mocked(invoke), 'code_steer_turn')).toEqual([
			{ sessionId: 'sess-1', message: 'how many tests', images: null, interrupts: true }
		]);
	});

	it('hands it back when the turn ended first, or core could not be reached', async () => {
		for (const answer of [
			() => false,
			() => {
				throw new Error('gone');
			}
		]) {
			vi.mocked(invoke).mockImplementation(invokeRouter({ code_steer_turn: answer }));
			const h = host({ status: 'running', coreTurnLive: true });
			await sendToSession(h, 'also the docs');
			await nextTask();
			expect(h.steeringSent).toEqual([]);
			expect(h.returnedSteering).toEqual(['also the docs']);
		}
	});

	it('queues it until core takes the turn, then sends the queue', async () => {
		vi.mocked(invoke).mockImplementation(invokeRouter({ code_steer_turn: true }));
		const h = host();
		let steered: Promise<unknown> = Promise.resolve();
		mocks.runLive.mockImplementation(async () => {
			steered = sendToSession(h, 'queued');
			await steered;
			expect(h.steering).toEqual([{ text: 'queued', images: [] }]);
			admit();
			expect(h.steering).toEqual([]);
			await nextTask();
			return answered();
		});
		await sendToSession(h, 'fix it');
		expect(invokeCalls(vi.mocked(invoke), 'code_steer_turn')).toEqual([
			{ sessionId: 'sess-1', message: 'queued', images: null }
		]);
	});

	it('answers a paused checkpoint instead', async () => {
		const h = host({ pauseCheckpoint: { id: 'c1' } });
		await sendToSession(h, 'go on');
		expect(h.checkpointGate.resolve).toHaveBeenCalledWith({
			action: 'continue',
			steering: { text: 'go on', images: [] }
		});
		expect(mocks.runLive).not.toHaveBeenCalled();
	});
});

describe('words said aloud', () => {
	const say = (h: Host, text: string) => sendToSession(h, text, { spoken: true });
	/** Let the first turn run what `meanwhile` does once core has it, and end with `result`. */
	function firstTurn(meanwhile: (h: Host) => unknown, result: Partial<CodeTurnResult> = {}) {
		mocks.runLive.mockImplementationOnce(async (h: Host) => {
			admit();
			await meanwhile(h);
			return answered(result);
		});
	}

	beforeEach(() => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({ code_steer_turn: true, code_subtask_notice_take: true })
		);
	});

	it('open a turn whose reply is written to be heard, until a message is typed', async () => {
		const h = host();
		const during: boolean[][] = [];
		mocks.runLive.mockImplementation(async (hh: Host) => {
			during.push([hh.spoken, hh.aloud]);
			return answered();
		});
		expect(await say(h, 'run the tests')).toBe(true);
		// A turn that the session starts itself follows what the user said last.
		h.subtaskNotices = [{ id: 'a', text: 'Subtask A done.' }];
		await flushWatchNotificationsOn(h);
		await sendToSession(h, 'typed');
		h.subtaskNotices = [{ id: 'b', text: 'Subtask B done.' }];
		await flushWatchNotificationsOn(h);
		expect(during).toEqual([
			[true, true],
			[true, false],
			[false, false],
			[false, false]
		]);
	});

	it('steer a running turn, and are the next message when it never took them', async () => {
		const h = host();
		firstTurn(
			async (hh) => {
				expect(await say(hh, 'only the unit tests')).toBe(true);
				await sendToSession(hh, 'typed too');
				await say(hh, 'and be quick');
			},
			{
				undeliveredSteering: [
					{ text: 'only the unit tests' },
					{ text: 'typed too' },
					{ text: 'and be quick' }
				]
			}
		);
		await sendToSession(h, 'run the tests');
		await idle(h);
		expect(asked(h)).toEqual(['run the tests', 'only the unit tests\n\nand be quick']);
		expect([h.spoken, h.aloud]).toEqual([true, true]);
		// What was typed goes back to the box, as ever.
		expect(h.returnedSteering).toEqual(['typed too']);
	});

	it('that core refused wait for the end of the turn, or go at once after it', async () => {
		vi.mocked(invoke).mockImplementation(invokeRouter({ code_steer_turn: false }));
		const h = host();
		firstTurn(async (hh) => {
			await say(hh, 'and the docs');
			expect(asked(hh)).toEqual(['fix it']);
		});
		await say(h, 'fix it');
		await idle(h);
		expect(asked(h)).toEqual(['fix it', 'and the docs']);

		// The refusal comes back after the turn's end.
		let refuse!: (taken: boolean) => void;
		vi.mocked(invoke).mockImplementation(
			invokeRouter({ code_steer_turn: () => new Promise((r) => (refuse = r as never)) })
		);
		let steered: Promise<unknown> = Promise.resolve();
		firstTurn(async (hh) => {
			steered = say(hh, 'one more');
		});
		await say(h, 'again');
		await vi.waitFor(() => expect(refuse).toBeDefined());
		refuse(false);
		await steered;
		await idle(h);
		expect(asked(h).slice(2)).toEqual(['again', 'one more']);
		expect(h.returnedSteering).toEqual([]);
	});

	it('are the next message after a failure too, and go back to the box after Stop', async () => {
		const late = { undeliveredSteering: [{ text: 'wait' }], added: [] };
		const failed = host();
		firstTurn((h) => say(h, 'wait'), { outcome: 'error', error: 'No model.', ...late });
		await say(failed, 'fix it');
		await idle(failed);
		expect(asked(failed)).toEqual(['fix it', 'wait']);

		const stopped = host();
		firstTurn((h) => say(h, 'wait'), { outcome: 'aborted', ...late });
		await say(stopped, 'fix it');
		await idle(stopped);
		expect(asked(stopped)).toEqual(['fix it']);
		expect(stopped.returnedSteering).toEqual(['wait']);
	});

	it('are sent when they came while the ended turn was being saved', async () => {
		const h = host();
		h.persist = vi.fn(async () => {
			if (asked(h).length === 1) await say(h, 'and push it');
		});
		firstTurn(() => {});
		await say(h, 'fix it');
		await idle(h);
		expect(asked(h)).toEqual(['fix it', 'and push it']);
		expect(h.steering).toEqual([]);
	});

	it('keep the name that they give the session after a turn that gave none', async () => {
		const h = host();
		const names: (string | null)[] = [];
		firstTurn((hh) => {
			names.push(hh.nameFrom);
			hh.unheard = [{ text: 'fix the login page', spoken: true }];
		});
		mocks.runLive.mockImplementation(async (hh: Host) => {
			names.push(hh.nameFrom);
			return answered();
		});
		await sendToSession(h, '/skills');
		await idle(h);
		expect(names).toEqual([null, 'fix the login page']);
		expect(h.nameFrom).toBeNull();
	});

	it('say whether they were sent', async () => {
		expect(await say(host({ closed: true }), 'hi')).toBe(false);
		expect(await say(host(), ' ')).toBe(false);
		const missing = host({ folderMissing: true });
		expect(await say(missing, 'hi')).toBe(false);
		expect(missing.returnedSteering).toEqual(['hi']);
		mocks.folderExists.mockResolvedValueOnce(false);
		expect(await say(host(), 'hi')).toBe(false);
		// The user stopped it before it started: nobody has to be told.
		mocks.runLive.mockResolvedValueOnce(answered({ outcome: 'aborted', added: [] }));
		expect(await say(host(), 'hi')).toBe(true);
	});
});

describe("a turn that another page's took the place of", () => {
	const note = 'Stopped: another window or browser started a turn in this session.';

	it('says so where it stopped, and the session follows the other', async () => {
		mocks.runLive.mockImplementation(async () => {
			admit();
			return answered({ outcome: 'aborted', replaced: true });
		});
		const h = host();
		await sendToSession(h, 'fix it');
		await idle(h);
		expect(h.lastError).toBeNull();
		expect(h.fileNotes).toEqual([{ text: note, at: 2 }]);
		// Nobody pressed Stop: the notices go on.
		expect(h.noticesHeld).toBe(false);
		expect(h.followNext).toHaveBeenCalled();
	});
});

describe('steering that no turn took', () => {
	it('goes back only to the page that sent it', async () => {
		mocks.runLive.mockImplementation(async (h: Host) => {
			h.steeringSent = [{ text: 'mine' }];
			return answered({ undeliveredSteering: [{ text: 'theirs' }, { text: 'mine' }] });
		});
		const h = host();
		await sendToSession(h, 'fix it');
		expect(h.returnedSteering).toEqual(['mine']);
	});
});

describe('runSessionTurn', () => {
	it('starts nothing while another turn runs', async () => {
		const h = host({ status: 'running' });
		expect(await runSessionTurn(h, { role: 'user', content: 'x' })).toBe(false);
		expect(mocks.runLive).not.toHaveBeenCalled();
	});

	it("follows core's own turn, without the session's notices", async () => {
		mocks.attach.mockResolvedValue(answered());
		const h = host();
		expect(await runSessionTurn(h, { role: 'user', content: 'notice' }, { attach: 't9' })).toBe(
			true
		);
		expect(mocks.attach.mock.calls[0][2]).toBe('t9');
		expect(mocks.takeNotice).not.toHaveBeenCalled();
		expect(mocks.runLive).not.toHaveBeenCalled();
	});

	it('gives up waiting on a save that hangs, and says the session has not saved', async () => {
		vi.useFakeTimers();
		try {
			const h = host({ persist: vi.fn(() => new Promise(() => {})) });
			const done = runSessionTurn(h, { role: 'user', content: 'x' });
			await vi.advanceTimersByTimeAsync(CLEANUP_WAIT_MS);
			expect(await done).toBe(true);
			expect(h.saveError).toBe('The session has not saved yet.');
			expect(mocks.logDebug).toHaveBeenCalledWith(
				'code',
				'turn cleanup gave up waiting',
				expect.objectContaining({ step: 'save' })
			);
		} finally {
			vi.useRealTimers();
		}
	});

	it('cuts the wait short when asked', async () => {
		const h = host({ persist: vi.fn(() => new Promise(() => {})) });
		const done = runSessionTurn(h, { role: 'user', content: 'x' });
		await vi.waitFor(() => expect(h.cutCleanup).not.toBeNull());
		h.cutCleanup?.();
		expect(await done).toBe(true);
		expect(h.saveError).toBe('The session has not saved yet.');
		expect(h.cutCleanup).toBeNull();
	});
});

describe('flushPrEventsOn', () => {
	const row = { auto_fix: true, pending: [{ kind: 'ci' }] };
	const pr = () => ({
		loaded: Promise.resolve(),
		row,
		afterTurn: vi.fn(),
		fixEnded: vi.fn(async () => {})
	});

	it("opens an Auto-fix turn with Auto-fix's message", async () => {
		mocks.takeAutoFix.mockResolvedValue('CI failed: fix it');
		const h = host({ pr: pr() });
		await flushPrEventsOn(h);
		expect(mocks.buildCallbacks.mock.calls[0][3]).toBe(true);
		expect(h.messages[0]).toEqual({ role: 'user', content: 'CI failed: fix it' });
		expect(h.flushing).toBe(false);
	});

	it('does nothing with Auto-fix off or nothing pending', async () => {
		for (const r of [null, { ...row, auto_fix: false }, { ...row, pending: [] }]) {
			await flushPrEventsOn(host({ pr: { loaded: Promise.resolve(), row: r } }));
		}
		expect(mocks.takeAutoFix).not.toHaveBeenCalled();
	});

	it('logs when the events cannot be taken, and opens no turn', async () => {
		mocks.takeAutoFix.mockRejectedValue(new Error('db locked'));
		const h = host({ pr: { loaded: Promise.resolve(), row } });
		await flushPrEventsOn(h);
		expect(mocks.logDebug).toHaveBeenCalledWith(
			'code',
			'Auto-fix could not take its events',
			expect.objectContaining({ error: 'db locked' })
		);
		expect(h.flushing).toBe(false);
		expect(mocks.runLive).not.toHaveBeenCalled();
	});

	it('says when its turn has ended, but not one the user stopped', async () => {
		mocks.takeAutoFix.mockResolvedValue('CI failed: fix it');
		const h = host({ pr: pr() });
		await flushPrEventsOn(h);
		expect(h.pr.fixEnded).toHaveBeenCalledTimes(1);

		mocks.runLive.mockResolvedValue(answered({ outcome: 'aborted', added: [] }));
		const stopped = host({ pr: pr() });
		await flushPrEventsOn(stopped);
		expect(stopped.pr.fixEnded).not.toHaveBeenCalled();
	});

	it('steers a turn that started while it took them, and waits for its end', async () => {
		let end = () => {};
		const h = host({
			pr: pr(),
			turnDone: new Promise<void>((resolve) => (end = resolve))
		});
		mocks.takeAutoFix.mockImplementation(async () => {
			h.status = 'running';
			return 'CI failed: fix it';
		});
		const flushed = flushPrEventsOn(h);
		await vi.waitFor(() => expect(h.steering).toEqual([{ text: 'CI failed: fix it', images: [] }]));
		expect(mocks.runLive).not.toHaveBeenCalled();
		expect(h.pr.fixEnded).not.toHaveBeenCalled();
		end();
		await flushed;
		expect(h.pr.fixEnded).toHaveBeenCalledTimes(1);
	});
});

describe('flushWatchNotificationsOn', () => {
	it("opens a turn with finished subtasks' results first", async () => {
		vi.mocked(invoke).mockImplementation(invokeRouter({ code_subtask_notice_take: true }));
		const h = host({ subtaskNotices: [{ id: 'a', text: 'Subtask A done.' }] });
		await flushWatchNotificationsOn(h);
		expect(h.subtaskNotices).toEqual([]);
		expect(String(h.messages[0].content)).toContain('Subtask A done.');
		expect(mocks.peekWatches).not.toHaveBeenCalled();
	});

	it('opens a turn for finished watched commands, and takes them', async () => {
		mocks.peekWatches.mockReturnValue([{ id: 'w1' }]);
		mocks.buildWatch.mockResolvedValue('npm test finished.');
		const h = host();
		await flushWatchNotificationsOn(h);
		expect(mocks.consumeWatches).toHaveBeenCalledWith(['w1']);
		expect(h.messages[0]).toEqual({ role: 'user', content: 'npm test finished.' });
	});

	it('leaves the watches for later when a turn starts while it reads them', async () => {
		mocks.peekWatches.mockReturnValue([{ id: 'w1' }]);
		const h = host();
		mocks.buildWatch.mockImplementation(async () => {
			h.status = 'running';
			return 'npm test finished.';
		});
		await flushWatchNotificationsOn(h);
		expect(mocks.consumeWatches).not.toHaveBeenCalled();
		expect(h.flushing).toBe(false);
	});

	it('waits while notices are held after a stop', async () => {
		const h = host({ noticesHeld: true, subtaskNotices: [{ id: 'x', text: 'x' }] });
		await flushWatchNotificationsOn(h);
		expect(h.subtaskNotices).toHaveLength(1);
	});

	it("leaves a subtask's result to the page that took it first", async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({ code_subtask_notice_take: (a) => a?.subtaskId === 'b' })
		);
		const h = host({
			subtaskNotices: [
				{ id: 'a', text: 'Subtask A done.' },
				{ id: 'b', text: 'Subtask B done.' }
			]
		});
		await flushWatchNotificationsOn(h);
		expect(asked(h)).toHaveLength(1);
		expect(asked(h)[0]).toContain('Subtask B done.');
		expect(asked(h)[0]).not.toContain('Subtask A done.');

		const other = host({ subtaskNotices: [{ id: 'a', text: 'Subtask A done.' }] });
		await flushWatchNotificationsOn(other);
		expect(asked(other)).toEqual([]);
		expect(mocks.peekWatches).toHaveBeenCalled();
	});

	it('keeps a result it has taken for the end of a turn that starts first', async () => {
		const h = host({ subtaskNotices: [{ id: 'a', text: 'Subtask A done.' }] });
		vi.mocked(invoke).mockImplementation(
			invokeRouter({
				code_subtask_notice_take: () => {
					h.status = 'running';
					return true;
				}
			})
		);
		await flushWatchNotificationsOn(h);
		expect(asked(h)).toEqual([]);
		h.status = 'idle';
		vi.mocked(invoke).mockImplementation(invokeRouter({ code_subtask_notice_take: false }));
		await flushWatchNotificationsOn(h);
		expect(asked(h)[0]).toContain('Subtask A done.');
	});
});
