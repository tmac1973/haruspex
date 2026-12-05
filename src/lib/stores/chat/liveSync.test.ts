import { describe, expect, it, vi } from 'vitest';

vi.mock('#lib/stores/chat/conversations.ts', () => ({ loadConversationMessages: vi.fn() }));

import { mergeConversationSummaries } from './liveSync';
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
