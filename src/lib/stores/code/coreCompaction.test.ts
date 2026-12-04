import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { ChatMessage } from '#lib/api.ts';
import type { CodeSessionHost } from '#lib/stores/code/types.ts';

const compactCodeThread = vi.fn();
const compactionDue = vi.fn();

vi.mock('#lib/code/compaction.ts', () => ({
	compactCodeThread: (...args: unknown[]) => compactCodeThread(...args),
	compactionDue: (...args: unknown[]) => compactionDue(...args),
	modelThread: ({ messages }: { messages: ChatMessage[] }) => messages
}));
vi.mock('#lib/agent/inferenceQueue.svelte.ts', () => ({
	withInferenceSlot: (_opts: unknown, work: () => Promise<unknown>) => work()
}));

const { compactBeforeCoreTurn } = await import('#lib/stores/code/coreCompaction.ts');

const thread: ChatMessage[] = [{ role: 'user', content: 'hello' }];
const old = { at: 2, summary: 'what came before', summarizedAt: 1 };
const model = { contextSize: 8000, calibrationKey: 'm' };

function host(usage: CodeSessionHost['usage'] = null): CodeSessionHost {
	return { id: 's1', compaction: old, usage } as unknown as CodeSessionHost;
}

function hooks() {
	return { onCompacting: vi.fn(), onCompacted: vi.fn() };
}

beforeEach(() => {
	compactCodeThread.mockReset();
	compactionDue.mockReset();
});

describe('compactBeforeCoreTurn', () => {
	it("sends the session's own summary when none is due", async () => {
		compactionDue.mockReturnValue(false);
		const h = hooks();
		const used = await compactBeforeCoreTurn(
			host(),
			thread,
			null,
			model,
			new AbortController().signal,
			h
		);
		expect(used).toBe(old);
		expect(compactCodeThread).not.toHaveBeenCalled();
		expect(h.onCompacting).not.toHaveBeenCalled();
	});

	it("judges by the last call's size only when it was the same model's", async () => {
		compactionDue.mockReturnValue(false);
		const signal = new AbortController().signal;
		await compactBeforeCoreTurn(
			host({ promptTokens: 7000, completionTokens: 10, contextSize: 8000 }),
			thread,
			null,
			model,
			signal,
			hooks()
		);
		expect(compactionDue).toHaveBeenLastCalledWith(thread, 8000, 7000, 'm');
		await compactBeforeCoreTurn(
			host({ promptTokens: 7000, completionTokens: 10, contextSize: 32000 }),
			thread,
			null,
			model,
			signal,
			hooks()
		);
		expect(compactionDue).toHaveBeenLastCalledWith(thread, 8000, 0, 'm');
	});

	it('summarises when one is due, and gives the session the new summary', async () => {
		const next = { at: 6, summary: 'more', summarizedAt: 2 };
		compactionDue.mockReturnValue(true);
		compactCodeThread.mockResolvedValue(next);
		const h = hooks();
		const used = await compactBeforeCoreTurn(
			host(),
			thread,
			null,
			model,
			new AbortController().signal,
			h
		);
		expect(used).toBe(next);
		expect(h.onCompacted).toHaveBeenCalledWith(next);
		expect(h.onCompacting.mock.calls).toEqual([[true], [false]]);
	});

	it('goes on with the old summary when summarising fails', async () => {
		compactionDue.mockReturnValue(true);
		compactCodeThread.mockRejectedValue(new Error('model server down'));
		const h = hooks();
		const used = await compactBeforeCoreTurn(
			host(),
			thread,
			null,
			model,
			new AbortController().signal,
			h
		);
		expect(used).toBe(old);
		expect(h.onCompacted).not.toHaveBeenCalled();
		expect(h.onCompacting).toHaveBeenLastCalledWith(false);
	});

	it('rejects when the turn was stopped meanwhile', async () => {
		const abort = new AbortController();
		compactionDue.mockReturnValue(true);
		compactCodeThread.mockImplementation(() => {
			abort.abort();
			return Promise.reject(new Error('aborted'));
		});
		await expect(
			compactBeforeCoreTurn(host(), thread, null, model, abort.signal, hooks())
		).rejects.toThrow('aborted');
	});
});
