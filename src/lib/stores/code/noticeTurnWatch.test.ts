import { describe, expect, it, vi } from 'vitest';

vi.mock('#lib/stores/coreEventBridge.svelte.ts', () => ({
	registerCoreEventListener: () => () => {}
}));
vi.mock('#lib/stores/code/registry.svelte.ts', () => ({ getOpenSessions: () => [] }));
vi.mock('#lib/code/db.ts', () => ({ loadCodeSession: vi.fn() }));
vi.mock('#lib/stores/code/turnDriver.ts', () => ({ runSessionTurn: vi.fn() }));

import { encodeCodeSession } from '#lib/code/session.ts';
import { emptyUsage } from '#lib/code/usageTotals.ts';
import {
	noteTurnFinished,
	noteTurnStarted,
	type NoticeTurnHost
} from '#lib/stores/code/noticeTurnWatch.ts';

function host(): NoticeTurnHost {
	const h = {
		id: 's1',
		closed: false,
		status: 'idle',
		coreTurnLive: false,
		externalTurn: null,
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
	return h as unknown as NoticeTurnHost;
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

const NOTICE = 'A background command you started with watch has finished.';

describe('a turn core started in an open session', () => {
	it("is followed as the session's own turn, which saves it", async () => {
		const h = host();
		const follow = vi.fn(() => Promise.resolve(true));
		noteTurnStarted(h, 't1', NOTICE, follow);
		expect(follow).toHaveBeenCalledWith(h, { role: 'user', content: NOTICE }, { attach: 't1' });
		expect(h.externalTurn).toBe('t1');

		// Its end: the page has the turn, and doesn't read core's copy over it.
		h.status = 'running';
		const load = vi.fn(() => Promise.resolve({ thread: saved, updated_at: 7 }));
		await noteTurnFinished(h, 't1', load);
		expect(load).not.toHaveBeenCalled();
		expect(h.externalTurn).toBeNull();
	});

	it('leaves a session running its own turn alone', async () => {
		const h = host();
		h.status = 'running';
		const follow = vi.fn(() => Promise.resolve(true));
		noteTurnStarted(h, 't1', NOTICE, follow);
		expect(follow).not.toHaveBeenCalled();

		const load = vi.fn(() => Promise.resolve({ thread: saved, updated_at: 7 }));
		await noteTurnFinished(h, 't1', load);
		expect(load).not.toHaveBeenCalled();
		expect(h.messages).toHaveLength(1);
	});

	it('reads the thread again for a turn it did not follow', async () => {
		const h = host();
		await noteTurnFinished(h, 't9', () => Promise.resolve({ thread: saved, updated_at: 7 }));
		expect(h.messages).toHaveLength(3);
		expect(h.synced.version).toBe(7);
		expect(h.flushWatchNotifications).toHaveBeenCalled();
	});
});
