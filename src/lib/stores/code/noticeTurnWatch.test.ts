import { describe, expect, it, vi } from 'vitest';

vi.mock('#lib/stores/coreEventBridge.svelte.ts', () => ({
	registerCoreEventListener: () => () => {},
	registerResyncListener: () => () => {}
}));
vi.mock('#lib/stores/code/registry.svelte.ts', () => ({ getOpenSessions: () => [] }));
vi.mock('#lib/stores/code/turnDriver.ts', () => ({ runSessionTurn: vi.fn() }));
vi.mock('#lib/stores/code/coreDriver.ts', () => ({ attachCoreCodeTurn: vi.fn() }));

import type { CodeSessionRecord } from '#lib/code/db.ts';
import { encodeCodeSession } from '#lib/code/session.ts';
import { emptyUsage } from '#lib/code/usageTotals.ts';
import {
	noteTurnFinished,
	noteTurnStarted,
	type NoticeTurnHost
} from '#lib/stores/code/noticeTurnWatch.ts';

type Host = NoticeTurnHost & { status: string };

function host(): Host {
	const h = {
		id: 's1',
		closed: false,
		status: 'idle',
		coreTurn: null,
		runningTurn: null,
		fileNotes: [],
		noticesSince: 0,
		branchSeenByAgent: undefined,
		messages: [{ role: 'user', content: 'build it' }],
		messageSteps: {},
		messageStats: {},
		messageStops: {},
		messageHistorySent: {},
		compaction: null,
		totals: emptyUsage(),
		flushWatchNotifications: vi.fn(() => Promise.resolve()),
		get busy() {
			return this.status !== 'idle';
		}
	};
	return h as unknown as Host;
}

const saved = encodeCodeSession({
	messages: [
		{ role: 'user', content: 'build it' },
		{ role: 'user', content: 'A background command you started with watch has finished.' },
		{ role: 'assistant', content: 'The build passed.' }
	],
	messageSteps: {},
	messageStats: {},
	messageStops: {},
	messageHistorySent: {},
	compaction: null,
	usage: null
});

const row = { thread: saved, updated_at: 7, notices_seen_at: 9, agent_branch: 'main' };
const load = () => vi.fn(() => Promise.resolve(row as unknown as CodeSessionRecord));

const NOTICE = 'A background command you started with watch has finished.';

describe('a turn that starts in an open session', () => {
	it("is followed as the session's own turn when core sent it, which saves it", async () => {
		const h = host();
		const attach = vi.fn(() => Promise.resolve(true));
		const follow = vi.fn(() => Promise.resolve());
		noteTurnStarted(h, 't1', NOTICE, attach, follow);
		expect(attach).toHaveBeenCalledWith(h, { role: 'user', content: NOTICE }, { attach: 't1' });
		expect(follow).not.toHaveBeenCalled();
		expect(h.coreTurn).toBe('t1');

		// Its end: the page has the turn, and doesn't read core's copy over it.
		const read = load();
		await noteTurnFinished(h, 't1', read);
		expect(read).not.toHaveBeenCalled();
		expect(h.runningTurn).toBeNull();
	});

	it('is shown when another page sent it', () => {
		const h = host();
		const attach = vi.fn(() => Promise.resolve(true));
		const follow = vi.fn(() => Promise.resolve());
		noteTurnStarted(h, 't1', null, attach, follow);
		expect(follow).toHaveBeenCalledWith(h, 't1');
		expect(attach).not.toHaveBeenCalled();
	});

	it('leaves a session running its own turn alone, until that has ended', async () => {
		const h = host();
		h.status = 'running';
		const attach = vi.fn(() => Promise.resolve(true));
		const follow = vi.fn(() => Promise.resolve());
		noteTurnStarted(h, 't1', NOTICE, attach, follow);
		noteTurnStarted(h, 't2', null, attach, follow);
		expect(attach).not.toHaveBeenCalled();
		expect(follow).not.toHaveBeenCalled();
		// Noted, for `followNext`.
		expect(h.runningTurn).toBe('t2');

		const read = load();
		await noteTurnFinished(h, 't1', read);
		expect(read).not.toHaveBeenCalled();
		expect(h.messages).toHaveLength(1);
		expect(h.runningTurn).toBe('t2');
	});

	it('is read from the saved thread when the session did not follow it', async () => {
		const h = host();
		await noteTurnFinished(h, 't9', load());
		expect(h.messages).toHaveLength(3);
		expect(h.synced.version).toBe(7);
		expect([h.noticesSince, h.branchSeenByAgent]).toEqual([9, 'main']);
		expect(h.flushWatchNotifications).toHaveBeenCalled();
	});
});
