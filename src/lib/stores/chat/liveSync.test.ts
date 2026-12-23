import { afterEach, describe, expect, it, vi } from 'vitest';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';

const h = vi.hoisted(() => ({
	listener: null as ((e: unknown) => void) | null,
	list: vi.fn(),
	load: vi.fn(),
	setDir: vi.fn()
}));

vi.mock('#lib/stores/chat/conversations.ts', () => ({
	loadConversationMessages: h.load,
	savedConversationIds: () => new Set()
}));
vi.mock('#lib/stores/coreEventBridge.svelte.ts', () => ({
	registerCoreEventListener: (fn: (e: unknown) => void) => {
		h.listener = fn;
		return () => {};
	},
	registerResyncListener: () => () => {}
}));
vi.mock('#lib/ipc/rpc.ts', () => ({ rpc: { db_list_conversations: h.list } }));
vi.mock('#lib/stores/session.svelte.ts', () => ({
	getActiveConversationId: () => 'a',
	setWorkingDirState: h.setDir
}));
vi.mock('#lib/stores/chat/state.svelte.ts', () => {
	let list: unknown[] = [];
	return {
		getConversations: () => list,
		setConversations: (next: unknown[]) => (list = next),
		runs: new Map()
	};
});

import { mergeConversationSummaries, startChatLiveSync, syncWorkingDirs } from './liveSync';
import type { Conversation } from '#lib/stores/chat/state.svelte.ts';

function conversation(id: string): Conversation {
	return {
		id,
		title: 'old',
		messages: [{ role: 'user', content: 'hi' }],
		createdAt: 1,
		updatedAt: 1,
		contextUsage: null,
		searchSteps: [],
		messageSteps: {},
		messageStats: {},
		messageStops: {},
		sourceUrls: [],
		isRestoringSession: false,
		sessionRestoreSkipped: false,
		unread: false
	};
}

function summary(id: string, title = 'new') {
	return { id, title, created_at: 1, updated_at: 2, unread: true };
}

describe('mergeConversationSummaries', () => {
	/**
	 * A running turn holds its conversation object and writes its answer to
	 * it. Another chat finishing refreshes the list; a copy here left the turn
	 * writing to an object nothing showed, and its chat stopped on screen.
	 */
	it('keeps a listed conversation as the same object', () => {
		const running = conversation('a');
		const merged = mergeConversationSummaries([running], [summary('a')]);
		expect(merged[0]).toBe(running);

		running.messages = [...running.messages, { role: 'assistant', content: 'answer' }];
		expect(merged[0].messages.at(-1)?.content).toBe('answer');
	});

	it('updates the title, time and unread mark in place', () => {
		const existing = conversation('a');
		mergeConversationSummaries([existing], [summary('a', 'renamed')]);
		expect(existing).toMatchObject({ title: 'renamed', updatedAt: 2, unread: true });
	});

	it('adds a conversation it has not seen, in the order the summaries give', () => {
		const existing = conversation('a');
		const merged = mergeConversationSummaries([existing], [summary('b'), summary('a')]);
		expect(merged.map((c) => c.id)).toEqual(['b', 'a']);
		expect(merged[0].messages).toEqual([]);
		expect(merged[1]).toBe(existing);
	});
});

describe('a turn another client ran', () => {
	afterEach(() => {
		vi.useRealTimers();
		h.list.mockReset();
		h.load.mockReset();
	});

	function complete(id: string) {
		h.listener?.({ type: 'turnComplete', session_id: id } as unknown as CoreEvent);
	}

	it('reads the open chat again, even though its messages are loaded', async () => {
		vi.useFakeTimers();
		h.list.mockResolvedValue([summary('a')]);
		startChatLiveSync();
		complete('a');
		await vi.advanceTimersByTimeAsync(300);
		expect(h.load).toHaveBeenCalledWith('a', { fresh: true });
	});

	it('keeps a reload asked for while a refresh runs', async () => {
		vi.useFakeTimers();
		let release: (v: unknown) => void = () => {};
		h.list.mockImplementationOnce(() => new Promise((r) => (release = r)));
		h.list.mockResolvedValue([summary('a')]);
		startChatLiveSync();
		// A chat the list doesn't know yet asks for a plain refresh.
		h.listener?.({ type: 'tokenDelta', session_id: 'b', delta: 'x' } as unknown as CoreEvent);
		await vi.advanceTimersByTimeAsync(300);
		complete('a');
		await vi.advanceTimersByTimeAsync(300);
		expect(h.load).not.toHaveBeenCalled();

		release([summary('a')]);
		await vi.advanceTimersByTimeAsync(0);
		expect(h.load).toHaveBeenCalledWith('a', { fresh: true });
	});
});

describe('syncWorkingDirs', () => {
	/**
	 * A chat made by a browser or the API reached the window only through
	 * the list, and the window ran its turns (its notice turns too) in the
	 * default folder instead of the chat's.
	 */
	it("takes a chat's folder when it is new here or changed elsewhere", () => {
		h.setDir.mockReset();
		syncWorkingDirs([
			{ id: 'made-elsewhere', working_dir: '/projects/ep' },
			{ id: 'no-folder', working_dir: '' },
			{ id: 'legacy', working_dir: null }
		]);
		expect(h.setDir.mock.calls).toEqual([
			['made-elsewhere', '/projects/ep'],
			['no-folder', null]
		]);

		// The same list again changes nothing, so a folder picked here and
		// not yet saved isn't put back.
		h.setDir.mockReset();
		syncWorkingDirs([{ id: 'made-elsewhere', working_dir: '/projects/ep' }]);
		expect(h.setDir).not.toHaveBeenCalled();

		// Another client moved it.
		syncWorkingDirs([{ id: 'made-elsewhere', working_dir: '/projects/other' }]);
		expect(h.setDir).toHaveBeenCalledWith('made-elsewhere', '/projects/other');
	});
});
