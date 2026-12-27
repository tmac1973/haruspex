import { describe, expect, it } from 'vitest';
import type { ChatMessage } from '#lib/api.ts';
import { mergeThreads } from '#lib/code/mergeThreads.ts';
import type { CodeSessionState } from '#lib/code/session.ts';
import { emptyUsage } from '#lib/code/usageTotals.ts';

const you = (content: string): ChatMessage => ({ role: 'user', content });
const model = (content: string): ChatMessage => ({ role: 'assistant', content });

function thread(messages: ChatMessage[], over: Partial<CodeSessionState> = {}): CodeSessionState {
	return {
		messages,
		messageSteps: {},
		messageStats: {},
		messageStops: {},
		messageHistorySent: {},
		...over
	};
}

const texts = (s: CodeSessionState) => s.messages.map((m) => m.content);
const base = [you('q'), model('a')];

describe('mergeThreads', () => {
	it('keeps the turns both sides added, the stored ones first', () => {
		const merged = mergeThreads(
			thread(base),
			thread([...base, you('mine'), model('my answer')]),
			thread([...base, you('theirs'), model('their answer')])
		);
		expect(texts(merged.state)).toEqual(['q', 'a', 'theirs', 'their answer', 'mine', 'my answer']);
		expect(merged.gained).toBe(true);
		expect(merged.movedTo(1)).toBe(1);
		expect(merged.movedTo(2)).toBe(4);
	});

	it('keeps a place past the last message right after that message', () => {
		const merged = mergeThreads(
			thread(base),
			thread([...base, you('mine')]),
			thread([...base, you('theirs'), model('their answer')])
		);
		expect(texts(merged.state).at(-1)).toBe('mine');
		expect(merged.movedTo(3)).toBe(5);
		expect(mergeThreads(thread([]), thread([]), thread(base)).movedTo(0)).toBe(0);
	});

	it('takes a turn both sides have once', () => {
		const both = [...base, you('told'), model('done')];
		const merged = mergeThreads(thread(base), thread(both), thread(both));
		expect(texts(merged.state)).toEqual(['q', 'a', 'told', 'done']);
		expect(merged.gained).toBe(false);
	});

	it('ends this page’s own turn before the turns stored after its progress', () => {
		const progress = [...base, you('mine'), model('working')];
		const merged = mergeThreads(
			thread(progress),
			thread([...progress, model('my answer')]),
			thread([...progress, you('theirs'), model('their answer')])
		);
		expect(texts(merged.state)).toEqual([
			'q',
			'a',
			'mine',
			'working',
			'my answer',
			'theirs',
			'their answer'
		]);
	});

	it('ends the stored turn before this page’s next one', () => {
		const progress = [...base, you('theirs'), model('working')];
		const merged = mergeThreads(
			thread(progress),
			thread([...progress, you('mine'), model('my answer')]),
			thread([...progress, model('their answer')])
		);
		expect(texts(merged.state).slice(3)).toEqual(['working', 'their answer', 'mine', 'my answer']);
	});

	it('keeps both answers to the same message, each with its question', () => {
		const merged = mergeThreads(
			thread(base),
			thread([...base, you('go on'), model('mine')]),
			thread([...base, you('go on'), model('theirs')])
		);
		expect(texts(merged.state)).toEqual(['q', 'a', 'go on', 'theirs', 'go on', 'mine']);
	});

	it('keeps a rewind on either side', () => {
		const long = [...base, you('q2'), model('a2')];
		const rewoundHere = mergeThreads(
			thread(long),
			thread(base),
			thread([...long, you('theirs'), model('t')])
		);
		expect(texts(rewoundHere.state)).toEqual(['q', 'a', 'theirs', 't']);
		const rewoundThere = mergeThreads(
			thread(long),
			thread([...long, you('mine'), model('m')]),
			thread(base)
		);
		expect(texts(rewoundThere.state)).toEqual(['q', 'a', 'mine', 'm']);
	});

	it('moves what is kept per message, and takes a stored change this page didn’t make', () => {
		const stats = (n: number) => ({ durationMs: n }) as never;
		const merged = mergeThreads(
			thread(base, { messageStops: { 1: 'complete' }, messageStats: { 1: stats(1) } }),
			thread([...base, you('mine'), model('m')], {
				messageStops: { 1: 'complete' },
				messageStats: { 1: stats(2), 3: stats(3) }
			}),
			thread([...base, you('theirs'), model('t')], {
				messageStops: { 1: 'max_iterations' as never },
				messageStats: { 1: stats(1), 3: stats(4) }
			})
		);
		expect(merged.state.messageStops).toEqual({ 1: 'max_iterations' });
		expect(merged.state.messageStats).toEqual({ 1: stats(2), 3: stats(4), 5: stats(3) });
	});

	it('keeps a summary only while the messages it covers are where they were', () => {
		const summary = { at: 2, summary: 'before', summarizedAt: 1 };
		const later = { at: 4, summary: 'more', summarizedAt: 2 };
		const mine = thread([...base, you('mine'), model('m')], { compaction: later });
		const theirs = thread([...base, you('theirs'), model('t')], { compaction: summary });
		expect(mergeThreads(thread(base), mine, theirs).state.compaction).toEqual(summary);
	});

	it('adds up what each side spent', () => {
		const usage = (n: number, costUsd: number | null) => ({
			...emptyUsage(),
			promptTokens: n,
			calls: n,
			costUsd
		});
		const merged = mergeThreads(
			thread(base, { usage: usage(10, null) }),
			thread(base, { usage: usage(15, 0.5) }),
			thread(base, { usage: usage(12, null) })
		);
		expect(merged.state.usage).toMatchObject({ promptTokens: 17, calls: 17, costUsd: 0.5 });
	});

	it('matches a message whose content parts are the same', () => {
		const picture = (): ChatMessage => ({
			role: 'user',
			content: [
				{ type: 'text', text: 'see' },
				{ type: 'image_url', image_url: { url: 'data:1' } }
			]
		});
		const merged = mergeThreads(thread([]), thread([picture()]), thread([picture()]));
		expect(merged.state.messages).toHaveLength(1);
	});
});
