import { describe, it, expect, vi, beforeEach } from 'vitest';
import { ApiError, chatCompletionStream, type ChatMessage, type StreamChunk } from '#lib/api.ts';
import { resetTokenCalibration, type ContextManagedInfo } from '#lib/agent/contextBudget.ts';
import type { LoopContext } from './context';
import {
	promptCacheFigures,
	raceWithAbort,
	samplingOptionsFor,
	streamFinalSynthesis
} from './modelCall';
import { applyContextGuard } from './responseRoom';

vi.mock('#lib/api.ts', async (importOriginal) => {
	const actual = await importOriginal<typeof import('#lib/api.ts')>();
	return {
		...actual,
		chatCompletionStream: vi.fn(actual.chatCompletionStream)
	};
});

vi.mock('#lib/debugLog.ts', async (importOriginal) =>
	(await import('#lib/testing/debugLog.ts')).mockDebugLog(importOriginal)
);

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore({}, () => {
		throw new Error('not available');
	})
);

describe('raceWithAbort', () => {
	it('returns the promise untouched without a signal', async () => {
		const p = Promise.resolve(1);
		expect(raceWithAbort(p)).toBe(p);
		await expect(raceWithAbort(p)).resolves.toBe(1);
	});

	it('rejects with AbortError when the signal is already aborted', async () => {
		const ac = new AbortController();
		ac.abort();
		const err = await raceWithAbort(Promise.resolve(1), ac.signal).catch((e) => e);
		expect(err).toBeInstanceOf(DOMException);
		expect(err.name).toBe('AbortError');
	});

	it('rejects with AbortError when aborted before the promise settles', async () => {
		const ac = new AbortController();
		let resolve!: (v: number) => void;
		const pending = new Promise<number>((r) => (resolve = r));
		const raced = raceWithAbort(pending, ac.signal);
		ac.abort();
		resolve(5);
		await expect(raced).rejects.toMatchObject({ name: 'AbortError' });
	});

	it('resolves with the value when the promise settles first', async () => {
		const ac = new AbortController();
		await expect(raceWithAbort(Promise.resolve('ok'), ac.signal)).resolves.toBe('ok');
		// A later abort has no effect on the settled result.
		ac.abort();
	});

	it('passes a rejection through unchanged', async () => {
		const ac = new AbortController();
		const boom = new Error('boom');
		await expect(raceWithAbort(Promise.reject(boom), ac.signal)).rejects.toBe(boom);
	});
});

function ctxWith(over: Record<string, unknown>): LoopContext {
	return {
		messages: [],
		codeMode: false,
		thinkingEnabled: null,
		samplingSource: 'profile',
		samplingParams: null,
		contextSize: 0,
		descriptor: { calibrationKey: 'test' },
		options: {},
		...over
	} as unknown as LoopContext;
}

describe('samplingOptionsFor', () => {
	const pythonTurn: ChatMessage[] = [
		{ role: 'user', content: 'plot it' },
		{
			role: 'assistant',
			content: '',
			tool_calls: [{ id: 'a', type: 'function', function: { name: 'run_python', arguments: '{}' } }]
		}
	];

	it('copies the turn sampling fields', () => {
		const params = { temperature: 0.2 } as LoopContext['samplingParams'];
		const ctx = ctxWith({
			thinkingEnabled: false,
			samplingSource: 'custom',
			samplingParams: params
		});
		expect(samplingOptionsFor(ctx, [{ role: 'user', content: 'hi' }])).toEqual({
			codeContext: false,
			thinkingEnabled: false,
			samplingSource: 'custom',
			samplingParams: params
		});
	});

	it('uses the coding profile in code mode regardless of messages', () => {
		expect(samplingOptionsFor(ctxWith({ codeMode: true }), []).codeContext).toBe(true);
	});

	it('detects Python work from the messages outside code mode', () => {
		expect(samplingOptionsFor(ctxWith({}), pythonTurn).codeContext).toBe(true);
	});
});

describe('applyContextGuard', () => {
	beforeEach(() => resetTokenCalibration());

	function bigConversation(): ChatMessage[] {
		return [
			{ role: 'system', content: 'sys' },
			{ role: 'user', content: 'old question' },
			{ role: 'assistant', content: 'a'.repeat(40_000) },
			{ role: 'user', content: 'latest question' }
		];
	}

	it('does nothing when the context size is unknown', () => {
		const events: ContextManagedInfo[] = [];
		const messages = bigConversation();
		const snapshot = structuredClone(messages);
		applyContextGuard(
			ctxWith({
				messages,
				contextSize: 0,
				options: { onContextManaged: (i: ContextManagedInfo) => events.push(i) }
			}),
			512
		);
		expect(messages).toEqual(snapshot);
		expect(events).toEqual([]);
	});

	it('does nothing when the prompt already fits', () => {
		const events: ContextManagedInfo[] = [];
		const messages: ChatMessage[] = [{ role: 'user', content: 'hi' }];
		applyContextGuard(
			ctxWith({
				messages,
				contextSize: 32_768,
				options: { onContextManaged: (i: ContextManagedInfo) => events.push(i) }
			}),
			512
		);
		expect(messages).toEqual([{ role: 'user', content: 'hi' }]);
		expect(events).toEqual([]);
	});

	it('shrinks an oversized prompt and reports what it did', () => {
		const events: ContextManagedInfo[] = [];
		const messages = bigConversation();
		const before = JSON.stringify(messages).length;
		applyContextGuard(
			ctxWith({
				messages,
				contextSize: 4096,
				options: { onContextManaged: (i: ContextManagedInfo) => events.push(i) }
			}),
			1024
		);
		expect(JSON.stringify(messages).length).toBeLessThan(before);
		expect(events).toHaveLength(1);
		expect(events[0].afterEst).toBeLessThan(events[0].beforeEst);
		// The newest user message survives.
		expect(messages.at(-1)).toEqual({ role: 'user', content: 'latest question' });
	});

	it('still shrinks without an onContextManaged listener', () => {
		const messages = bigConversation();
		const before = JSON.stringify(messages).length;
		applyContextGuard(ctxWith({ messages, contextSize: 4096 }), 1024);
		expect(JSON.stringify(messages).length).toBeLessThan(before);
	});
});

describe('promptCacheFigures', () => {
	const usage = { prompt_tokens: 30_000, completion_tokens: 10, total_tokens: 30_010 };

	it('reads cached_tokens, as llama-server, vLLM and OpenRouter report it', () => {
		expect(
			promptCacheFigures({ ...usage, prompt_tokens_details: { cached_tokens: 29_000 } })
		).toEqual({ prompt: 30_000, cached: 29_000, processed: 1_000 });
	});

	it("falls back to an older llama-server's timings", () => {
		expect(
			promptCacheFigures({
				...usage,
				timings: { cache_n: 9_000, prompt_n: 21_000, prompt_ms: 812.4 }
			})
		).toEqual({ prompt: 30_000, cached: 9_000, processed: 21_000, ms: 812 });
	});

	it('is null when the server reported neither', () => {
		expect(promptCacheFigures(usage)).toBeNull();
	});

	it('names no field with "token", which the log would redact', () => {
		const figures = promptCacheFigures({ ...usage, prompt_tokens_details: { cached_tokens: 0 } });
		expect(Object.keys(figures!).some((k) => /token/i.test(k))).toBe(false);
	});
});

describe('streamFinalSynthesis — in-band errors and context overflow', () => {
	const mockStream = vi.mocked(chatCompletionStream);

	beforeEach(() => {
		resetTokenCalibration();
		mockStream.mockReset();
	});

	function synthesisCtx(messages: ChatMessage[], contextSize = 8192): LoopContext {
		return ctxWith({
			messages,
			contextSize,
			maxResponseTokens: 1024,
			responseRoom: { limit: 1024, fullReserve: false },
			thinkingEnabled: true,
			reasoningEffort: null,
			descriptor: {
				kind: 'local',
				calibrationKey: 'test-synth',
				reasoningMode: { kind: 'none' },
				reasoningSupported: false,
				reasoningEffort: null,
				samplingFamily: null,
				discoveredSampling: null
			},
			options: {
				onStreamChunk: vi.fn()
			}
		});
	}

	it('throws ApiError on an in-band chunk.error instead of falling back as empty', async () => {
		mockStream.mockImplementation(async function* () {
			yield {
				delta: {},
				finish_reason: null,
				error: { message: 'Upstream provider error', code: 502 }
			} as StreamChunk;
		});

		const ctx = synthesisCtx([{ role: 'user', content: 'hi' }]);
		const tools = [
			{
				type: 'function' as const,
				function: { name: 'web_search', description: '', parameters: {} }
			}
		];
		await expect(streamFinalSynthesis(ctx, tools, {}, {}, true, true)).rejects.toThrow(ApiError);
		// Must not retry with thinking=false or tools=undefined after an explicit error.
		expect(mockStream).toHaveBeenCalledTimes(1);
	});

	it('recalibrates and retries once when final synthesis hits a context-overflow 400', async () => {
		mockStream
			.mockImplementationOnce(
				() =>
					({
						[Symbol.asyncIterator]: () => ({
							next: () =>
								Promise.reject(
									new ApiError(
										'request (9500 tokens) exceeds the available context size (8192 tokens)',
										400
									)
								)
						})
					}) as unknown as AsyncGenerator<StreamChunk>
			)
			.mockImplementationOnce(async function* () {
				yield { delta: { content: 'Recovered answer.' }, finish_reason: 'stop' } as StreamChunk;
			});

		const managed: ContextManagedInfo[] = [];
		const ctx = synthesisCtx(
			[
				{ role: 'system', content: 'sys' },
				{ role: 'user', content: 'old question' },
				{ role: 'assistant', content: 'x'.repeat(20_000) },
				{ role: 'user', content: 'latest' }
			],
			8192
		);
		ctx.options.onContextManaged = (info) => managed.push(info);

		const res = await streamFinalSynthesis(ctx, undefined, {}, {}, true, false);
		expect(res.totalContent).toBe('Recovered answer.'.length);
		expect(mockStream).toHaveBeenCalledTimes(2);
		expect(managed.length).toBeGreaterThanOrEqual(1);
	});
});
