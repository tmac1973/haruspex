import { describe, expect, it, vi } from 'vitest';

vi.mock('#lib/stores/coreEventBridge.svelte.ts', () => ({
	registerCoreEventListener: () => () => {}
}));
vi.mock('#lib/stores/code/registry.svelte.ts', () => ({ getOpenSessions: () => [] }));
vi.mock('#lib/code/db.ts', () => ({ loadCodeSession: vi.fn() }));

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

describe('a turn core started in an open session', () => {
	it('shows running, then reads the saved thread when it ends', async () => {
		const h = host();
		noteTurnStarted(h, 't1');
		expect(h.status).toBe('running');
		expect(h.coreTurnLive).toBe(true);

		await noteTurnFinished(h, 't1', () => Promise.resolve({ thread: saved }));
		expect(h.messages).toHaveLength(3);
		expect(h.status).toBe('idle');
		expect(h.coreTurnLive).toBe(false);
		expect(h.externalTurn).toBeNull();
		expect(h.flushWatchNotifications).toHaveBeenCalled();
	});

	it('leaves a session running its own turn alone', async () => {
		const h = host();
		h.status = 'running';
		noteTurnStarted(h, 't1');
		expect(h.externalTurn).toBeNull();

		const load = vi.fn(() => Promise.resolve({ thread: saved }));
		await noteTurnFinished(h, 't1', load);
		expect(load).not.toHaveBeenCalled();
		expect(h.messages).toHaveLength(1);
	});

	it('reads the thread again for a turn that ended before it was seen', async () => {
		const h = host();
		await noteTurnFinished(h, 't9', () => Promise.resolve({ thread: saved }));
		expect(h.messages).toHaveLength(3);
		expect(h.status).toBe('idle');
	});
});
