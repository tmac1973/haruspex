import { describe, it, expect, vi, beforeEach } from 'vitest';
import type { ChatCompletionResponse, ChatMessage, StreamChunk, ToolDefinition } from '#lib/api.ts';
import { runAgentLoop, type AgentLoopOptions } from '#lib/agent/loop.ts';
import { logDebug } from '#lib/debugLog.ts';

const api = vi.hoisted(() => {
	class ApiError extends Error {
		constructor(
			message: string,
			public statusCode?: number
		) {
			super(message);
		}
	}
	return {
		ApiError,
		chatCompletion: vi.fn(),
		chatCompletionStream: vi.fn(),
		// No real backoff in tests; a test that cares replaces it.
		abortableDelay: vi.fn(async () => {})
	};
});

const toolsMock = vi.hoisted(() => ({
	executeTool: vi.fn(),
	getToolSchemas: vi.fn(),
	coerceCallArguments: vi.fn((_name: string, args: Record<string, unknown>) => args)
}));

vi.mock('#lib/api.ts', async (importOriginal) => {
	// The real error classes and messageText: pure, and a copy here could
	// drift from what the loop really sees. Only the network calls are faked.
	const { ResponseCutOffError, messageText, isRetriableStatus } =
		await importOriginal<typeof import('#lib/api.ts')>();
	return {
		ApiError: api.ApiError,
		ResponseCutOffError,
		messageText,
		isRetriableStatus,
		abortableDelay: api.abortableDelay,
		chatCompletion: api.chatCompletion,
		chatCompletionStream: api.chatCompletionStream
	};
});

vi.mock('#lib/agent/tools/index.ts', () => ({
	executeTool: toolsMock.executeTool,
	getToolSchemas: toolsMock.getToolSchemas,
	coerceCallArguments: toolsMock.coerceCallArguments
}));

vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		getChatTemplateKwargs: vi.fn(() => ({})),
		getSamplingParams: vi.fn(() => ({})),
		getOpenRouterReasoningParam: vi.fn(() => null),
		getSettings: vi.fn(() => ({
			contextSize: 32768,
			inferenceBackend: { mode: 'local' as const }
		})),
		getActiveLocalModelFilename: vi.fn(() => ''),
		getApiKeyValue: vi.fn(() => undefined),
		hasEnabledEmailAccount: vi.fn(() => false),
		hasEnabledCalendarAccount: vi.fn(() => false),
		hasEnabledContactsAccount: vi.fn(() => false)
	})
);

vi.mock('#lib/debugLog.ts', async (importOriginal) =>
	(await import('#lib/testing/debugLog.ts')).mockDebugLog(importOriginal, {
		isVerbosePayloads: () => false
	})
);

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore({}, () => {
		throw new Error('not available');
	})
);

const TOOLS: ToolDefinition[] = [
	{ type: 'function', function: { name: 'fs_read_text', description: '', parameters: {} } }
];

const c = (delta: StreamChunk['delta'], finish_reason: string | null = null): StreamChunk => ({
	delta,
	finish_reason
});

/** A stream the mock replays, one chunk per `next()`. */
function streamOf(chunks: StreamChunk[]) {
	return (async function* () {
		for (const ch of chunks) yield ch;
	})();
}

/** A round that reasons, says a line, and calls fs_read_text on `path`. */
function toolRound(id: string, path: string): StreamChunk[] {
	const args = JSON.stringify({ path });
	return [
		c({ reasoning_content: 'Need to look ' }),
		c({ reasoning_content: 'at it.' }),
		c({ content: 'Reading.' }),
		c({ tool_calls: [{ index: 0, id, type: 'function', function: { name: 'fs_read_text' } }] }),
		c({ tool_calls: [{ index: 0, function: { arguments: args.slice(0, 7) } }] }),
		c({ tool_calls: [{ index: 0, function: { arguments: args.slice(7) } }] }),
		c({}, 'tool_calls'),
		{
			delta: {},
			finish_reason: null,
			usage: { prompt_tokens: 100, completion_tokens: 20, total_tokens: 120 }
		}
	];
}

/** A stream that ends in an in-band error, as `parseSSEData` hands one over. */
function inBandError(error: NonNullable<StreamChunk['error']>): StreamChunk[] {
	return [{ delta: {}, finish_reason: 'error', error, errorPayload: JSON.stringify({ error }) }];
}

function answerRound(text: string): StreamChunk[] {
	return [c({ reasoning_content: 'Done.' }), c({ content: text }), c({}, 'stop')];
}

let streams: StreamChunk[][];
let sent: ChatMessage[][];

beforeEach(() => {
	vi.clearAllMocks();
	streams = [];
	sent = [];
	toolsMock.getToolSchemas.mockReturnValue(TOOLS);
	toolsMock.executeTool.mockResolvedValue({ result: 'file body' });
	api.chatCompletionStream.mockImplementation((opts: { messages: ChatMessage[] }) => {
		sent.push(structuredClone(opts.messages));
		const next = streams.shift();
		if (!next) throw new Error('test: no stream queued');
		return streamOf(next);
	});
});

function options(over: Partial<AgentLoopOptions> = {}): AgentLoopOptions {
	return {
		messages: [{ role: 'user', content: 'fix the bug' }],
		onToolStart: vi.fn(),
		onToolEnd: vi.fn(),
		onStreamChunk: vi.fn(),
		onComplete: vi.fn(),
		onError: vi.fn(),
		streamToolRounds: true,
		...over
	};
}

describe('streamed tool rounds', () => {
	it('stream every tool round and never make a non-streaming call', async () => {
		streams.push(toolRound('a', 'src/a.ts'), answerRound('Fixed.'));
		const opts = options();

		await runAgentLoop(opts);

		expect(api.chatCompletion).not.toHaveBeenCalled();
		expect(api.chatCompletionStream).toHaveBeenCalledTimes(2);
		// The assembled call ran with its arguments parsed, and its id kept.
		expect(opts.onToolStart).toHaveBeenCalledWith({
			id: 'a',
			name: 'fs_read_text',
			arguments: { path: 'src/a.ts' }
		});
		expect(sent[1].at(-2)).toMatchObject({
			role: 'assistant',
			tool_calls: [{ id: 'a', function: { name: 'fs_read_text' } }]
		});
		expect(sent[1].at(-1)).toMatchObject({ role: 'tool', tool_call_id: 'a' });
	});

	it('mark live deltas provisional and commit only the answer', async () => {
		streams.push(toolRound('a', 'src/a.ts'), answerRound('Fixed.'));
		const opts = options();

		await runAgentLoop(opts);

		const calls = vi.mocked(opts.onStreamChunk).mock.calls;
		const provisional = calls.filter(([, meta]) => meta?.provisional).map(([ch]) => ch.delta);
		const committed = calls.filter(([, meta]) => !meta?.provisional).map(([ch]) => ch);
		expect(provisional).toEqual([
			{ reasoning_content: 'Need to look ' },
			{ reasoning_content: 'at it.' },
			{ content: 'Reading.' },
			{ reasoning_content: 'Done.' },
			{ content: 'Fixed.' }
		]);
		// The last round had no calls: its text is committed once, as the
		// non-streaming path commits it, reasoning included.
		expect(committed).toEqual([
			{ delta: { content: '<think>Done.</think>\n\nFixed.' }, finish_reason: 'stop' }
		]);
		expect(opts.onComplete).toHaveBeenCalledTimes(1);
	});

	it('report each call as it is written, and each round as it starts', async () => {
		streams.push(toolRound('a', 'src/a.ts'), answerRound('Fixed.'));
		const onToolCallDelta = vi.fn();
		const onToolRoundStart = vi.fn();
		await runAgentLoop(options({ onToolCallDelta, onToolRoundStart }));

		expect(onToolRoundStart).toHaveBeenCalledTimes(2);
		expect(onToolCallDelta.mock.calls).toEqual([
			[0, { id: 'a', name: 'fs_read_text', argsSoFar: '' }],
			[0, { id: 'a', name: 'fs_read_text', argsSoFar: '{"path"' }],
			[0, { id: 'a', name: 'fs_read_text', argsSoFar: '{"path":"src/a.ts"}' }]
		]);
	});

	it('hand reasoning and usage over once per call, as the non-streaming path does', async () => {
		streams.push(toolRound('a', 'src/a.ts'), answerRound('Fixed.'));
		const onReasoning = vi.fn();
		const onUsageUpdate = vi.fn();
		await runAgentLoop(options({ onReasoning, onUsageUpdate }));

		expect(onReasoning.mock.calls).toEqual([['Need to look at it.'], ['Done.']]);
		expect(onUsageUpdate).toHaveBeenCalledTimes(1);
		expect(onUsageUpdate).toHaveBeenCalledWith({
			prompt_tokens: 100,
			completion_tokens: 20,
			total_tokens: 120
		});
	});

	it('retry once on a context-overflow 400, which arrives before any data', async () => {
		const overflow = new api.ApiError(
			'Server error: {"error":{"type":"exceed_context_size_error","n_prompt_tokens":40000,"n_ctx":32768}}',
			400
		);
		// The request is refused, so the stream fails on its first read.
		api.chatCompletionStream.mockImplementationOnce(() => ({
			[Symbol.asyncIterator]: () => ({ next: () => Promise.reject(overflow) })
		}));
		streams.push(answerRound('Fixed.'));
		const onToolRoundStart = vi.fn();
		const opts = options({ onToolRoundStart, contextSize: 32768 });

		await runAgentLoop(opts);

		expect(api.chatCompletionStream).toHaveBeenCalledTimes(2);
		expect(onToolRoundStart).toHaveBeenCalledTimes(2);
		expect(opts.onError).not.toHaveBeenCalled();
		expect(opts.onComplete).toHaveBeenCalledTimes(1);
	});

	it("retry once on vLLM's overflow 400 too", async () => {
		const overflow = new api.ApiError(
			'Server error: {"error":{"message":"This model\'s maximum context length is 32768 tokens. However, you requested 4096 output tokens and your prompt contains at least 28673 input tokens, for a total of at least 32769 tokens.","type":"BadRequestError","code":400}}',
			400
		);
		api.chatCompletionStream.mockImplementationOnce(() => ({
			[Symbol.asyncIterator]: () => ({ next: () => Promise.reject(overflow) })
		}));
		streams.push(answerRound('Fixed.'));
		const opts = options({ contextSize: 32768 });

		await runAgentLoop(opts);

		expect(api.chatCompletionStream).toHaveBeenCalledTimes(2);
		expect(opts.onError).not.toHaveBeenCalled();
		expect(opts.onComplete).toHaveBeenCalledTimes(1);
	});

	it('refuse a call cut off by the output limit, as the non-streaming path does', async () => {
		streams.push(
			[
				c({ tool_calls: [{ index: 0, id: 'w', function: { name: 'fs_read_text' } }] }),
				c({ tool_calls: [{ index: 0, function: { arguments: '{"path": "src/very' } }] }),
				c({}, 'length')
			],
			answerRound('Fixed.')
		);
		const opts = options();

		await runAgentLoop(opts);

		expect(toolsMock.executeTool).not.toHaveBeenCalled();
		// The retry nudge went out, and the turn still finished.
		expect(sent).toHaveLength(2);
		expect(sent[1].at(-1)?.role).toBe('user');
		expect(opts.onComplete).toHaveBeenCalledTimes(1);
	});

	it('surface an in-band stream error instead of an empty answer', async () => {
		const died = inBandError({ code: 502, message: 'upstream died' });
		streams.push(died, died, died);
		const opts = options();

		await expect(runAgentLoop(opts)).rejects.toThrow('upstream died');
		// The first try and two retries.
		expect(api.chatCompletionStream).toHaveBeenCalledTimes(3);
	});

	it('retry a round that a transient in-band error ended, and log what it had begun', async () => {
		// MiniMax's: no code, after the model began a call.
		const minimax = { message: 'Internal server error. Please retry your request.' };
		streams.push(
			[
				c({
					tool_calls: [{ index: 0, id: 'x', type: 'function', function: { name: 'use_tool' } }]
				}),
				c({ tool_calls: [{ index: 0, function: { arguments: '{"na' } }] }),
				...inBandError(minimax)
			],
			toolRound('a', 'src/a.ts'),
			answerRound('Fixed.')
		);
		const onToolRoundStart = vi.fn();
		const opts = options({ onToolRoundStart });

		await runAgentLoop(opts);

		expect(api.abortableDelay).toHaveBeenCalledTimes(1);
		// The failed try, its retry, and the answer round each start a round,
		// so the UI drops what it showed of the failed try.
		expect(onToolRoundStart).toHaveBeenCalledTimes(3);
		// Only the retried round's call ran.
		expect(toolsMock.executeTool).toHaveBeenCalledTimes(1);
		expect(opts.onToolStart).toHaveBeenCalledWith(expect.objectContaining({ id: 'a' }));
		expect(opts.onComplete).toHaveBeenCalledTimes(1);
		expect(vi.mocked(logDebug)).toHaveBeenCalledWith(
			'agent',
			'streamed tool round: in-band error',
			expect.objectContaining({
				attempt: 0,
				chunks: 2,
				error: minimax,
				transient: true,
				partialToolCalls: [{ name: 'use_tool', argsLen: 4 }]
			})
		);
		const inBandCall = vi
			.mocked(logDebug)
			.mock.calls.find((call) => call[1] === 'streamed tool round: in-band error');
		expect(inBandCall?.[2]).not.toHaveProperty('payload');
		expect(
			(inBandCall?.[2] as { partialToolCalls: unknown[] }).partialToolCalls[0]
		).not.toHaveProperty('argsStart');
	});

	it('not retry an in-band client error', async () => {
		streams.push(inBandError({ code: 400, message: 'bad request' }));

		await expect(runAgentLoop(options())).rejects.toThrow('bad request');
		expect(api.chatCompletionStream).toHaveBeenCalledTimes(1);
		expect(api.abortableDelay).not.toHaveBeenCalled();
	});

	it('stop when the turn is cancelled while waiting to retry', async () => {
		api.abortableDelay.mockRejectedValueOnce(new DOMException('Aborted', 'AbortError'));
		streams.push(inBandError({ message: 'Internal server error.' }));

		await expect(runAgentLoop(options())).rejects.toMatchObject({ name: 'AbortError' });
		expect(api.chatCompletionStream).toHaveBeenCalledTimes(1);
	});

	it('stop on abort mid-round', async () => {
		const abort = new AbortController();
		api.chatCompletionStream.mockImplementationOnce(() =>
			(async function* (): AsyncGenerator<StreamChunk> {
				yield c({ reasoning_content: 'hmm' });
				abort.abort();
				throw new DOMException('Aborted', 'AbortError');
			})()
		);
		const opts = options({ signal: abort.signal });

		await expect(runAgentLoop(opts)).rejects.toMatchObject({ name: 'AbortError' });

		expect(toolsMock.executeTool).not.toHaveBeenCalled();
		expect(api.chatCompletionStream).toHaveBeenCalledTimes(1);
	});
});

describe('what a streamed round keeps', () => {
	it('keep the text written alongside the calls on the message carrying them', async () => {
		streams.push(toolRound('a', 'src/a.ts'), answerRound('Fixed.'));
		await runAgentLoop(options());

		// Without reasoning: that goes back only through reasoning_details.
		expect(sent[1].at(-2)).toEqual({
			role: 'assistant',
			content: 'Reading.',
			tool_calls: [
				{
					id: 'a',
					type: 'function',
					function: { name: 'fs_read_text', arguments: '{"path":"src/a.ts"}' }
				}
			]
		});
	});

	it('keep the text but not a call the model wrote as text', async () => {
		const call =
			'<tool_call>\n{"name": "fs_read_text", "arguments": {"path": "b.ts"}}\n</tool_call>';
		streams.push(
			[c({ content: 'Let me look at b.\n' }), c({ content: call }), c({}, 'stop')],
			answerRound('Fixed.')
		);
		await runAgentLoop(options());

		expect(toolsMock.executeTool).toHaveBeenCalledWith(
			'fs_read_text',
			{ path: 'b.ts' },
			expect.anything()
		);
		expect(sent[1].at(-2)).toMatchObject({ role: 'assistant', content: 'Let me look at b.' });
	});

	it('send OpenRouter reasoning_details back, merged from the fragments', async () => {
		const F = 'anthropic-claude-v1';
		streams.push(
			[
				c({ reasoning_details: [{ type: 'reasoning.text', text: 'Look ', format: F, index: 0 }] }),
				c({ reasoning_details: [{ type: 'reasoning.text', text: 'first.', format: F, index: 0 }] }),
				c({
					reasoning_details: [{ type: 'reasoning.text', signature: 'sig', format: F, index: 0 }]
				}),
				...toolRound('a', 'src/a.ts')
			],
			answerRound('Fixed.')
		);
		await runAgentLoop(options());

		expect(sent[1].at(-2)?.reasoning_details).toEqual([
			{ type: 'reasoning.text', text: 'Look first.', signature: 'sig', format: F, index: 0 }
		]);
	});

	it('record which provider wrote the reasoning_details', async () => {
		const servedBy = { provider: 'Google AI Studio', model: 'google/gemini-4-argon' };
		streams.push(
			[
				{
					...c({ reasoning_details: [{ type: 'reasoning.encrypted', data: 'x', index: 0 }] }),
					served_by: servedBy
				},
				...toolRound('a', 'src/a.ts')
			],
			answerRound('Fixed.')
		);
		await runAgentLoop(options());

		expect(sent[1].at(-2)?.served_by).toEqual(servedBy);
	});

	it('stream the forced final tool call too', async () => {
		const submit: ToolDefinition = {
			type: 'function',
			function: { name: 'submit', description: '', parameters: {} }
		};
		toolsMock.getToolSchemas.mockReturnValue([...TOOLS, submit]);
		streams.push(answerRound('Nothing to report.'), [
			c({ tool_calls: [{ index: 0, id: 's', function: { name: 'submit', arguments: '{}' } }] }),
			c({}, 'tool_calls')
		]);
		const onToolCallDelta = vi.fn();
		const opts = options({ forceFinalTool: 'submit', onToolCallDelta });

		await runAgentLoop(opts);

		expect(api.chatCompletion).not.toHaveBeenCalled();
		expect(onToolCallDelta).toHaveBeenCalledWith(0, { id: 's', name: 'submit', argsSoFar: '{}' });
		expect(opts.onToolStart).toHaveBeenCalledWith(expect.objectContaining({ name: 'submit' }));
	});
});

describe('without streamToolRounds', () => {
	const text = (content: string): ChatCompletionResponse => ({ content, finish_reason: 'stop' });

	it('tool rounds stay non-streaming, with the same request and no provisional chunks', async () => {
		const queue: ChatCompletionResponse[] = [
			{
				content: null,
				finish_reason: 'tool_calls',
				tool_calls: [
					{
						id: 'a',
						type: 'function',
						function: { name: 'fs_read_text', arguments: '{"path":"a.ts"}' }
					}
				]
			},
			text('Fixed.')
		];
		api.chatCompletion.mockImplementation(async () => queue.shift()!);
		const signal = new AbortController().signal;
		const onToolCallDelta = vi.fn();
		const onToolRoundStart = vi.fn();
		const opts = options({
			streamToolRounds: undefined,
			signal,
			onToolCallDelta,
			onToolRoundStart
		});

		await runAgentLoop(opts);

		expect(api.chatCompletionStream).not.toHaveBeenCalled();
		expect(api.chatCompletion).toHaveBeenCalledTimes(2);
		// Exactly two arguments, as before: the request and the signal.
		for (const call of api.chatCompletion.mock.calls) {
			expect(call).toHaveLength(2);
			expect(call[1]).toBe(signal);
			expect(Object.keys(call[0]).sort()).toEqual(
				['backend', 'chat_template_kwargs', 'max_tokens', 'messages', 'reasoning', 'tools'].sort()
			);
		}
		expect(onToolCallDelta).not.toHaveBeenCalled();
		expect(onToolRoundStart).not.toHaveBeenCalled();
		// The call's message carries no text, as before.
		const second = api.chatCompletion.mock.calls[1][0] as { messages: ChatMessage[] };
		expect(second.messages.at(-2)).toMatchObject({ role: 'assistant', content: '' });
		const calls = vi.mocked(opts.onStreamChunk).mock.calls;
		expect(calls).toEqual([[{ delta: { content: 'Fixed.' }, finish_reason: 'stop' }]]);
	});
});
