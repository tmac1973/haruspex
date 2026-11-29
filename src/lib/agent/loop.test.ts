import { describe, it, expect, vi, beforeEach, onTestFinished, type Mock } from 'vitest';
import { MAX_LENGTH_CONTINUE_RETRIES, NUDGE_NOTE, automaticCheck } from './loop/nudges';
import type {
	ChatCompletionResponse,
	ChatMessage,
	StreamChunk,
	ToolDefinition,
	Usage
} from '#lib/api.ts';
import { runAgentLoop, type AgentLoopOptions } from '#lib/agent/loop.ts';
import { NOT_THE_USER } from './loop/toolImages';

// ---------------------------------------------------------------------------
// Mock seams. iteration.ts talks to the model via chatCompletion (the
// non-streaming per-iteration "tool check") and chatCompletionStream (the
// final-synthesis re-stream), and dispatches tools via the registry's
// executeTool/getToolSchemas. Everything else in its module graph
// (parser, nudges, context-budget) runs for real.
// ---------------------------------------------------------------------------

const api = vi.hoisted(() => ({
	chatCompletion: vi.fn(),
	chatCompletionStream: vi.fn()
}));

const toolsMock = vi.hoisted(() => ({
	executeTool: vi.fn(),
	getToolSchemas: vi.fn(),
	// The real one coerces against the tool's schema; identity unless a test says otherwise.
	coerceCallArguments: vi.fn((_name: string, args: Record<string, unknown>) => args)
}));

vi.mock('#lib/api.ts', async (importOriginal) => {
	// The real error classes and messageText: pure, and a copy here could
	// drift from what the loop really sees. Only the network calls are faked.
	const { ApiError, ResponseCutOffError, messageText } =
		await importOriginal<typeof import('#lib/api.ts')>();
	return {
		ApiError,
		ResponseCutOffError,
		messageText,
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
		getChatTemplateKwargs: vi.fn(() => ({ enable_thinking: true })),
		getSamplingParams: vi.fn(() => ({
			temperature: 0.6,
			top_p: 0.95,
			top_k: 20,
			min_p: 0.0,
			presence_penalty: 1.0
		})),
		getOpenRouterReasoningParam: vi.fn(() => null),
		getSettings: vi.fn(() => ({
			contextSize: 32768,
			inferenceBackend: { mode: 'local' as const }
		})),
		// Read by the real resolveBackendDescriptor when buildLoopContext resolves
		// the per-turn descriptor.
		getActiveLocalModelFilename: vi.fn(() => ''),
		getApiKeyValue: vi.fn(() => undefined),
		hasEnabledEmailAccount: vi.fn(() => false),
		hasEnabledCalendarAccount: vi.fn(() => false),
		hasEnabledContactsAccount: vi.fn(() => false)
	})
);

vi.mock('#lib/markdown.ts', async (importOriginal) => ({
	// Keep the real reasoning splitter: it is pure, it defines the
	// reasoning/answer contract the loop reports against, and faking it here
	// would let the two drift without any test noticing.
	...(await importOriginal<typeof import('#lib/markdown.ts')>())
}));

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

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

const TOOL_SCHEMAS: ToolDefinition[] = [
	{ type: 'function', function: { name: 'fetch_url', description: 'Fetch a URL', parameters: {} } }
];

function textResponse(
	content: string | null,
	finish = 'stop',
	usage?: Usage
): ChatCompletionResponse {
	return { content, finish_reason: finish, usage };
}

function toolCallResponse(
	calls: Array<{ id: string; name: string; args: string }>
): ChatCompletionResponse {
	return {
		content: null,
		finish_reason: 'tool_calls',
		tool_calls: calls.map((c) => ({
			id: c.id,
			type: 'function' as const,
			function: { name: c.name, arguments: c.args }
		}))
	};
}

function contentChunk(content: string, finish: string | null = null): StreamChunk {
	return { delta: { content }, finish_reason: finish };
}

function usageChunk(usage: Usage): StreamChunk {
	return { delta: {}, finish_reason: null, usage };
}

/** A callback mock that can stand in for any of the loop's typed callbacks. */
// eslint-disable-next-line @typescript-eslint/no-explicit-any -- what vitest 3's vi.fn() was
type CallbackMock = Mock<(...args: any[]) => any>;

interface LoopCallbacks {
	onToolStart: CallbackMock;
	onToolEnd: CallbackMock;
	onStreamChunk: CallbackMock;
	onComplete: CallbackMock;
	onError: CallbackMock;
	onUsageUpdate: CallbackMock;
	onCallStats: CallbackMock;
	onReasoning: CallbackMock;
}

function makeOptions(overrides: Partial<AgentLoopOptions> = {}): {
	options: AgentLoopOptions;
	cb: LoopCallbacks;
} {
	const cb: LoopCallbacks = {
		onToolStart: vi.fn(),
		onToolEnd: vi.fn(),
		onStreamChunk: vi.fn(),
		onComplete: vi.fn(),
		onError: vi.fn(),
		onUsageUpdate: vi.fn(),
		onCallStats: vi.fn(),
		onReasoning: vi.fn()
	};
	const options: AgentLoopOptions = {
		messages: [{ role: 'user', content: 'hi' }],
		...cb,
		...overrides
	};
	return { options, cb };
}

/** Assemble the streamed text from every onStreamChunk invocation. */
function streamedText(cb: LoopCallbacks): string {
	return cb.onStreamChunk.mock.calls
		.map((call) => (call[0] as StreamChunk).delta.content ?? '')
		.join('');
}

function flattenText(messages: ChatMessage[]): string[] {
	return messages.map((m) => (typeof m.content === 'string' ? m.content : '[parts]'));
}

// Per-test scripted responses. chatCompletion pops nonStreamQueue;
// chatCompletionStream pops streamQueue. Both snapshot the messages
// array at call time (the loop mutates it in place).
let nonStreamQueue: ChatCompletionResponse[];
let nonStreamSnapshots: ChatMessage[][];
let streamQueue: StreamChunk[][];
let streamSnapshots: ChatMessage[][];
let streamTools: Array<ToolDefinition[] | undefined>;
let streamToolChoice: unknown[];
let streamKwargs: unknown[];
let streamMaxTokens: Array<number | undefined>;
let nonStreamMaxTokens: Array<number | undefined>;

beforeEach(() => {
	vi.clearAllMocks();
	nonStreamQueue = [];
	nonStreamSnapshots = [];
	streamQueue = [];
	streamSnapshots = [];
	streamTools = [];
	streamToolChoice = [];
	streamKwargs = [];
	streamMaxTokens = [];
	nonStreamMaxTokens = [];

	toolsMock.getToolSchemas.mockReturnValue(TOOL_SCHEMAS);
	toolsMock.executeTool.mockResolvedValue({ result: 'ok' });

	api.chatCompletion.mockImplementation(
		async (opts: { messages: ChatMessage[]; max_tokens?: number }) => {
			nonStreamSnapshots.push(structuredClone(opts.messages));
			nonStreamMaxTokens.push(opts.max_tokens);
			const next = nonStreamQueue.shift();
			if (!next) throw new Error('test: nonStreamQueue exhausted');
			return next;
		}
	);

	api.chatCompletionStream.mockImplementation(
		(opts: {
			messages: ChatMessage[];
			tools?: ToolDefinition[];
			tool_choice?: unknown;
			max_tokens?: number;
			chat_template_kwargs?: unknown;
		}) => {
			streamSnapshots.push(structuredClone(opts.messages));
			streamTools.push(opts.tools);
			streamToolChoice.push(opts.tool_choice);
			streamKwargs.push(opts.chat_template_kwargs);
			streamMaxTokens.push(opts.max_tokens);
			const chunks = streamQueue.shift() ?? [];
			return (async function* () {
				for (const c of chunks) yield c;
			})();
		}
	);
});

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

describe('runAgentLoop: plain answer paths', () => {
	it('commits a clean non-stream answer directly without re-streaming', async () => {
		const usage = { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 };
		nonStreamQueue.push(textResponse('Hello there!', 'stop', usage));
		const { options, cb } = makeOptions();

		await runAgentLoop(options);

		expect(api.chatCompletionStream).not.toHaveBeenCalled();
		expect(streamedText(cb)).toBe('Hello there!');
		expect(cb.onStreamChunk).toHaveBeenCalledWith({
			delta: { content: 'Hello there!' },
			finish_reason: 'stop'
		});
		// One completion per turn: the chat store commits the message on it.
		expect(cb.onComplete).toHaveBeenCalledTimes(1);
		expect(cb.onError).not.toHaveBeenCalled();
		// Usage / call-stats plumbing from the non-streaming tool check.
		expect(cb.onUsageUpdate).toHaveBeenCalledWith(usage);
		expect(cb.onCallStats).toHaveBeenCalledWith(
			expect.objectContaining({
				durationMs: expect.any(Number),
				completionTokens: 5,
				// No reasoning in this response, so the split is all answer.
				reasoningChars: 0,
				reasoningTokens: 0,
				reasoningMs: 0
			})
		);
		expect(cb.onReasoning).not.toHaveBeenCalled();
	});

	it('re-streams the final answer when the tool check returns no content', async () => {
		const usage = { prompt_tokens: 5, completion_tokens: 7, total_tokens: 12 };
		nonStreamQueue.push(textResponse(null, 'stop'));
		streamQueue.push([
			contentChunk('Hel'),
			contentChunk('lo'),
			{ delta: {}, finish_reason: 'stop' },
			usageChunk(usage)
		]);
		const { options, cb } = makeOptions();

		await runAgentLoop(options);

		expect(api.chatCompletionStream).toHaveBeenCalled();
		// No-tools synthesis keeps the tool list available.
		expect(streamTools[0]).toEqual(TOOL_SCHEMAS);
		// No tool ran yet, so the model may still call one.
		expect(streamToolChoice[0]).toBeUndefined();
		expect(streamedText(cb)).toBe('Hello');
		// One completion per turn: the chat store commits the message on it.
		expect(cb.onComplete).toHaveBeenCalledTimes(1);
		expect(cb.onError).not.toHaveBeenCalled();
		// Usage / call-stats plumbing from the streamed usage chunk.
		expect(cb.onUsageUpdate).toHaveBeenCalledWith(usage);
		expect(cb.onCallStats).toHaveBeenCalledWith(
			expect.objectContaining({
				durationMs: expect.any(Number),
				completionTokens: 7,
				reasoningChars: 0,
				reasoningTokens: 0,
				reasoningMs: 0
			})
		);
	});

	it('surfaces a cut-off answer as a ResponseCutOffError after a length-truncated synthesis', async () => {
		nonStreamQueue.push(textResponse(null, 'stop'));
		streamQueue.push([contentChunk('Partial answ', 'length')]);
		const { options, cb } = makeOptions();

		await runAgentLoop(options);

		expect(cb.onComplete).toHaveBeenCalled();
		expect(cb.onError).toHaveBeenCalled();
		const err = cb.onError.mock.calls[0][0] as Error;
		// An ApiError subclass in the real module, so callers that show API errors
		// still do; typed so a caller that can use a partial answer can keep it.
		expect(err.name).toBe('ResponseCutOffError');
		// Must name the limit that actually ran out (the per-response output cap)
		// and point at the setting that changes it. The old copy told the user to
		// raise the context size, which is a different dial and does nothing here.
		expect(err.message).toContain('ran out of room');
		expect(err.message).toContain('response limit');
		expect(err.message).toContain('Model defaults');
		expect(err.message).not.toMatch(/increase the context size/);
		// onComplete fires before the in-band error.
		expect(cb.onComplete.mock.invocationCallOrder[0]).toBeLessThan(
			cb.onError.mock.invocationCallOrder[0]
		);
	});
});

/**
 * Regressions from a real report: Qwen 3.8 27B, 256K context, shell code mode,
 * asked for a whole HTML game in one shot. It produced nothing usable after
 * 6.5 minutes. The llama.cpp trace showed two calls that generated exactly
 * 16384 and exactly 8192 tokens — both caps, not stopping points — from
 * *identical* prompts (`sim_best = 1.000`). The first call's 16K of reasoning
 * was discarded rather than continued, and the visible answer was capped at a
 * hardcoded 8192 that no setting could raise.
 */
describe('runAgentLoop: response-token ceiling', () => {
	it('streams the final answer at the turn ceiling, not a hardcoded literal', async () => {
		// The bug: final synthesis used its own FINAL_SYNTHESIS_MAX_TOKENS = 8192,
		// so shell code mode's pinned budget (and the Model defaults setting, and
		// the file-write ceiling) applied only to the tool-check call and never to
		// the answer the user actually reads.
		nonStreamQueue.push(textResponse(null, 'stop'));
		streamQueue.push([contentChunk('answer', 'stop')]);
		const { options } = makeOptions({ maxResponseTokens: 40000 });

		await runAgentLoop(options);

		expect(nonStreamMaxTokens[0]).toBe(40000);
		expect(streamMaxTokens[0]).toBe(40000);
	});

	it('falls back to the default ceiling on both calls when none is given', async () => {
		nonStreamQueue.push(textResponse(null, 'stop'));
		streamQueue.push([contentChunk('answer', 'stop')]);
		const { options } = makeOptions();

		await runAgentLoop(options);

		expect(streamMaxTokens[0]).toBe(nonStreamMaxTokens[0]);
		expect(streamMaxTokens[0]).toBe(8192);
	});

	it('lets a large window raise a job turn’s ceiling, up to 32K', async () => {
		const ceiling = async (o: Partial<AgentLoopOptions>) => {
			nonStreamQueue.push(textResponse(null, 'stop'));
			streamQueue.push([contentChunk('answer', 'stop')]);
			nonStreamMaxTokens.length = 0;
			await runAgentLoop(makeOptions(o).options);
			return nonStreamMaxTokens[0];
		};
		// Run 94: a 256K window, an 8K setting, a research report cut off.
		expect(await ceiling({ contextSize: 262_144, scaleResponseToContext: true })).toBe(32_768);
		// A small window never drops below the setting.
		expect(await ceiling({ contextSize: 32_768, scaleResponseToContext: true })).toBe(8192);
		// Only when asked: Chat keeps exactly what the user set.
		expect(await ceiling({ contextSize: 262_144 })).toBe(8192);
		// A pinned ceiling still wins.
		expect(
			await ceiling({
				contextSize: 262_144,
				scaleResponseToContext: true,
				maxResponseTokens: 12_000
			})
		).toBe(12_000);
	});
});

describe('runAgentLoop: truncation before any tool call', () => {
	it('asks for the answer instead of re-sending an identical prompt', async () => {
		// The reported failure: cut off mid-reasoning on iteration 1, having
		// called no tool. `tryContinueOnLength` was gated on `usedTools`, so
		// nothing recovered it and nothing was appended to `messages` — the next
		// call re-derived everything from the same prompt.
		nonStreamQueue.push(textResponse('<think>long deliberation</think>', 'length'));
		nonStreamQueue.push(textResponse('the finished answer', 'stop'));
		const { options, cb } = makeOptions();

		await runAgentLoop(options);

		// The prompt must have MOVED ON. Identical snapshots are the exact
		// signature of the wasted call in the report.
		expect(nonStreamSnapshots[1]).not.toEqual(nonStreamSnapshots[0]);
		expect(nonStreamSnapshots[1].length).toBeGreaterThan(nonStreamSnapshots[0].length);
		const nudge = flattenText(nonStreamSnapshots[1]).at(-1) ?? '';
		expect(nudge).toContain('cut off');
		expect(nudge).toContain('still thinking');
		// Reasoning-only: there is no partial answer worth echoing back.
		expect(nonStreamSnapshots[1].some((m) => m.role === 'assistant')).toBe(false);
		expect(streamedText(cb)).toBe('the finished answer');
		expect(cb.onError).not.toHaveBeenCalled();
	});

	it('resumes a partial answer with Continue., stripping the think block', async () => {
		nonStreamQueue.push(textResponse('<think>plan</think>\n\n<html>partial', 'length'));
		nonStreamQueue.push(textResponse('</html>', 'stop'));
		const { options, cb } = makeOptions();

		await runAgentLoop(options);

		const echoed = nonStreamSnapshots[1].find((m) => m.role === 'assistant');
		expect(echoed).toBeDefined();
		// Reasoning reaches the chat template through its own field; re-sending
		// literal tags here would nest a second block inside the template's own.
		expect(echoed?.content).toBe('<html>partial');
		expect(flattenText(nonStreamSnapshots[1]).at(-1)).toBe('Continue.');
		expect(cb.onError).not.toHaveBeenCalled();
	});

	it('gives up after the retry bound instead of eating the iteration budget', async () => {
		// A model that overruns every time must reach the actionable error, not
		// spin silently to maxIterations.
		for (let i = 0; i < 6; i++) {
			nonStreamQueue.push(textResponse('<think>still going</think>', 'length'));
		}
		streamQueue.push([contentChunk('partial', 'length')]);
		const { options, cb } = makeOptions();

		await runAgentLoop(options);

		// The first call and its retries, then the final synthesis.
		expect(api.chatCompletion).toHaveBeenCalledTimes(1 + MAX_LENGTH_CONTINUE_RETRIES);
		expect(api.chatCompletionStream).toHaveBeenCalled();
		const err = cb.onError.mock.calls[0][0] as Error;
		expect(err.message).toContain('response limit');
	});
});

describe('runAgentLoop: the model a tool sees', () => {
	it("is the turn's own, so a tool's model calls follow the job", async () => {
		nonStreamQueue.push(
			toolCallResponse([{ id: 'r1', name: 'research_url', args: '{"url":"https://x.test"}' }]),
			textResponse('done')
		);
		toolsMock.executeTool.mockResolvedValue({ result: 'ok' });
		const backend = { baseUrl: 'http://compute:3000' };
		const { options } = makeOptions({ backend });
		await runAgentLoop(options);
		expect(toolsMock.executeTool).toHaveBeenCalledWith(
			'research_url',
			{ url: 'https://x.test' },
			expect.objectContaining({ backend })
		);
	});
});

describe('runAgentLoop: the forced final tool', () => {
	it('is always offered, even when the allowlist leaves it out', async () => {
		// The chain's asset stage listed its read tools but not its submit tool.
		// The model never called a tool it was not given, and the forced call
		// then named a tool missing from the request: vLLM refused it with a
		// 400, the turn ended empty, and the chain lost its art.
		// The answer, then the forced call, which comes back empty.
		nonStreamQueue.push(textResponse('done'), textResponse(''));
		const { options, cb } = makeOptions({
			toolAllowlist: ['fs_read_text'],
			forceFinalTool: 'submit_plan_asset_spec'
		});
		await runAgentLoop(options);
		expect(api.chatCompletion).toHaveBeenCalledTimes(2);
		expect(cb.onError).not.toHaveBeenCalled();
		expect(toolsMock.getToolSchemas).toHaveBeenCalledWith(
			expect.objectContaining({ toolAllowlist: ['fs_read_text', 'submit_plan_asset_spec'] })
		);
	});

	it('leaves an unrestricted turn unrestricted', async () => {
		nonStreamQueue.push(textResponse('done'), textResponse(''));
		const { options, cb } = makeOptions({ forceFinalTool: 'submit_plan_asset_spec' });
		await runAgentLoop(options);
		expect(cb.onError).not.toHaveBeenCalled();
		expect(toolsMock.getToolSchemas).toHaveBeenCalledWith(
			expect.objectContaining({ toolAllowlist: undefined })
		);
	});
});

describe('runAgentLoop: what onToolStart sees', () => {
	it('is the arguments as the tool will run with them, coerced to its schema', async () => {
		// A stage that captures a structured answer from onToolStart read the
		// model's raw arguments: `entries` sent as a JSON string was walked
		// character by character, and a night's asset spec came out empty.
		nonStreamQueue.push(
			toolCallResponse([
				{ id: 'c1', name: 'submit_plan_asset_spec', args: '{"entries":"[{\\"id\\":\\"coin\\"}]"}' }
			]),
			textResponse('done')
		);
		toolsMock.executeTool.mockResolvedValue({ result: 'recorded' });
		toolsMock.coerceCallArguments.mockImplementationOnce((_n, args) => ({
			...args,
			entries: JSON.parse(String(args.entries))
		}));
		const { options, cb } = makeOptions();
		await runAgentLoop(options);
		expect(toolsMock.coerceCallArguments).toHaveBeenCalledWith('submit_plan_asset_spec', {
			entries: '[{"id":"coin"}]'
		});
		expect(cb.onToolStart).toHaveBeenCalledWith({
			id: 'c1',
			name: 'submit_plan_asset_spec',
			arguments: { entries: [{ id: 'coin' }] }
		});
	});
});

describe('runAgentLoop: parallel tool calls', () => {
	const researchCalls = ['a', 'b', 'c'].map((id) => ({
		id,
		name: 'research_url',
		args: JSON.stringify({ url: `https://${id}.example`, focus: 'x' })
	}));

	/** executeTool that records how many calls overlap, finishing in reverse. */
	function overlappingTools() {
		let inFlight = 0;
		let peak = 0;
		const contexts: Array<{ runInSlot?: unknown }> = [];
		toolsMock.executeTool.mockImplementation(
			async (_name: string, args: { url: string }, ctx: { runInSlot?: unknown }) => {
				contexts.push(ctx);
				peak = Math.max(peak, ++inFlight);
				// Later calls finish sooner, so arrival order is the reverse of call order.
				const wait = { 'https://a.example': 30, 'https://b.example': 20 }[args.url] ?? 10;
				await new Promise((r) => setTimeout(r, wait));
				inFlight--;
				return { result: `findings for ${args.url}` };
			}
		);
		return { peak: () => peak, contexts };
	}

	function toolMessages(): string[] {
		return nonStreamSnapshots[1]
			.filter((m) => m.role === 'tool')
			.map((m) => m.tool_call_id as string);
	}

	it('runs read-only calls side by side on a parallel lane, results in call order', async () => {
		const settings = await import('#lib/stores/settings.ts');
		const local = vi.mocked(settings.getSettings).getMockImplementation()!;
		onTestFinished(() => {
			vi.mocked(settings.getSettings).mockImplementation(local);
		});
		vi.mocked(settings.getSettings).mockReturnValue({
			contextSize: 32768,
			inferenceBackend: {
				mode: 'remote',
				remoteBaseUrl: 'http://compute:3000',
				allowParallelInference: true
			}
		} as never);
		nonStreamQueue.push(toolCallResponse(researchCalls), textResponse('Done.'));
		const tools = overlappingTools();
		const { options, cb } = makeOptions();

		await runAgentLoop(options);

		expect(tools.peak()).toBe(3);
		expect(toolMessages()).toEqual(['a', 'b', 'c']);
		expect(tools.contexts.every((c) => typeof c.runInSlot === 'function')).toBe(true);
		// The UI hears each call finish as it does.
		expect(cb.onToolEnd.mock.calls.map((c) => c[0].id)).toEqual(['c', 'b', 'a']);
	});

	it('runs them one at a time on the local lane', async () => {
		nonStreamQueue.push(toolCallResponse(researchCalls), textResponse('Done.'));
		const tools = overlappingTools();
		const { options } = makeOptions();

		await runAgentLoop(options);

		expect(tools.peak()).toBe(1);
		expect(toolMessages()).toEqual(['a', 'b', 'c']);
		expect(tools.contexts.every((c) => c.runInSlot === undefined)).toBe(true);
	});
});

describe('runAgentLoop: skills', () => {
	it("offers the turn's skills and hands them to the tools", async () => {
		nonStreamQueue.push(
			toolCallResponse([{ id: 'c1', name: 'load_skill', args: '{"name":"deploy"}' }]),
			textResponse('Done.')
		);
		const { options } = makeOptions({
			messages: [
				{ role: 'user', content: '<skill_content name="lint">\nold\n</skill_content>\nhi' }
			],
			skills: { catalog: [{ name: 'deploy', description: 'd', tools: [] }], projectRoot: '/repo' }
		});

		await runAgentLoop(options);

		expect(toolsMock.getToolSchemas).toHaveBeenCalledWith(
			expect.objectContaining({ skillNames: ['deploy'] })
		);
		const ctx = toolsMock.executeTool.mock.calls[0][2] as {
			skills: { names: string[]; projectRoot: string; loaded: Set<string> };
		};
		expect(ctx.skills.names).toEqual(['deploy']);
		expect(ctx.skills.projectRoot).toBe('/repo');
		// Skills already in the conversation count as loaded.
		expect([...ctx.skills.loaded]).toEqual(['lint']);
	});

	it('lets a skill run with /name read its files, with autonomous use off', async () => {
		nonStreamQueue.push(textResponse('Done.'));
		const withFiles =
			'<skill_content name="pdf">\nbody\n<skill_resources>\n  <file>ref.md</file>\n</skill_resources>\n</skill_content>';
		const { options } = makeOptions({
			messages: [{ role: 'user', content: `${withFiles}\n\n/pdf merge` }],
			skills: { catalog: [], projectRoot: null }
		});

		await runAgentLoop(options);

		expect(toolsMock.getToolSchemas).toHaveBeenCalledWith(
			expect.objectContaining({ skillNames: [], skillFileNames: ['pdf'] })
		);
	});

	it('offers none without them', async () => {
		nonStreamQueue.push(textResponse('Done.'));
		await runAgentLoop(makeOptions().options);
		expect(toolsMock.getToolSchemas).toHaveBeenCalledWith(
			expect.objectContaining({ skillNames: undefined })
		);
	});
});

describe('runAgentLoop: tool-call round trip', () => {
	it('executes the tool and threads the assistant/tool messages into the next call', async () => {
		nonStreamQueue.push(
			toolCallResponse([
				{ id: 'call_abc', name: 'fetch_url', args: '{"url":"https://example.com"}' }
			]),
			textResponse('Final answer.')
		);
		toolsMock.executeTool.mockResolvedValue({ result: 'Page text here' });
		const { options, cb } = makeOptions();

		await runAgentLoop(options);

		// One call from the model, one execution: a re-dispatch would repeat side effects.
		expect(toolsMock.executeTool).toHaveBeenCalledTimes(1);
		expect(toolsMock.executeTool).toHaveBeenCalledWith(
			'fetch_url',
			{ url: 'https://example.com' },
			expect.objectContaining({ workingDir: null, deepResearch: false, shellMode: false })
		);
		expect(cb.onToolStart).toHaveBeenCalledWith({
			id: 'call_abc',
			name: 'fetch_url',
			arguments: { url: 'https://example.com' }
		});
		expect(cb.onToolEnd).toHaveBeenCalledWith(
			{ id: 'call_abc', name: 'fetch_url', arguments: { url: 'https://example.com' } },
			'Page text here',
			undefined,
			undefined,
			undefined,
			// heroImage — this page declared none.
			undefined,
			// fileDiff — only Code-tab writes carry one.
			undefined
		);

		// The second model call must see the assistant tool_calls message and
		// the matching tool result.
		const second = nonStreamSnapshots[1];
		const assistantMsg = second.find((m) => m.role === 'assistant');
		expect(assistantMsg).toEqual({
			role: 'assistant',
			content: '',
			tool_calls: [
				{
					id: 'call_abc',
					type: 'function',
					function: { name: 'fetch_url', arguments: '{"url":"https://example.com"}' }
				}
			]
		});
		const toolMsg = second.find((m) => m.role === 'tool');
		expect(toolMsg).toEqual({
			role: 'tool',
			tool_call_id: 'call_abc',
			// Successful fetches get a [Source: url] header prepended.
			content: '[Source: https://example.com]\n\nPage text here'
		});

		expect(streamedText(cb)).toBe('Final answer.');
		expect(cb.onComplete).toHaveBeenCalled();
	});

	it('adds an [Image: url] line when the fetched page declared a hero image', async () => {
		nonStreamQueue.push(
			toolCallResponse([
				{ id: 'call_img', name: 'fetch_url', args: '{"url":"https://example.com"}' }
			]),
			textResponse('Final answer.')
		);
		toolsMock.executeTool.mockResolvedValue({
			result: 'Page text here',
			heroImage: 'https://cdn.example.com/hero.jpg'
		});
		const { options, cb } = makeOptions();

		await runAgentLoop(options);

		const toolMsg = nonStreamSnapshots[1].find((m) => m.role === 'tool');
		expect(toolMsg?.content).toBe(
			'[Source: https://example.com]\n[Image: https://cdn.example.com/hero.jpg]\n\nPage text here'
		);
		expect(cb.onComplete).toHaveBeenCalled();
	});

	it('omits the [Image:] line entirely when the page declared none', async () => {
		nonStreamQueue.push(
			toolCallResponse([
				{ id: 'call_noimg', name: 'fetch_url', args: '{"url":"https://example.com"}' }
			]),
			textResponse('Final answer.')
		);
		// An empty field is something a small model will try to fill in, so
		// the line must be absent rather than present-and-blank.
		toolsMock.executeTool.mockResolvedValue({ result: 'Page text here' });
		const { options, cb } = makeOptions();

		await runAgentLoop(options);

		const toolMsg = nonStreamSnapshots[1].find((m) => m.role === 'tool');
		expect(toolMsg?.content).toBe('[Source: https://example.com]\n\nPage text here');
		expect(toolMsg?.content).not.toContain('[Image:');
		expect(cb.onComplete).toHaveBeenCalled();
	});

	it('sends images buffered by a tool after its result, in a message of their own', async () => {
		nonStreamQueue.push(
			toolCallResponse([{ id: 'c1', name: 'fs_read_image', args: '{"path":"cat.png"}' }]),
			textResponse('I see a cat.')
		);
		toolsMock.executeTool.mockImplementation(
			async (_name: string, _args: unknown, ctx: { pendingImages: unknown[] }) => {
				ctx.pendingImages.push({ path: 'cat.png', dataUrl: 'data:image/png;base64,AAA' });
				return { result: 'Loaded image cat.png' };
			}
		);
		const onMessageAdded = vi.fn();
		const { options, cb } = makeOptions({ workingDir: '/tmp/wd', onMessageAdded });

		await runAgentLoop(options);

		const second = nonStreamSnapshots[1];
		// The request stays as typed; the picture follows the tool result.
		expect(second.find((m) => m.role === 'user')!.content).toBe('hi');
		expect(second.slice(-2).map((m) => m.role)).toEqual(['tool', 'user']);
		expect(second[second.length - 1].content).toEqual([
			{
				type: 'text',
				text: `[Images from your tool calls] ${NOT_THE_USER} In order:\n1. cat.png`
			},
			{ type: 'image_url', image_url: { url: 'data:image/png;base64,AAA' } }
		]);
		// Not reported to the caller, so it is never saved with the thread.
		expect(onMessageAdded).toHaveBeenCalled();
		const added = onMessageAdded.mock.calls.map(([m]) => m as ChatMessage);
		expect(added.some((m) => Array.isArray(m.content))).toBe(false);
		expect(cb.onComplete).toHaveBeenCalled();
	});

	it('passes the option flags through to getToolSchemas', async () => {
		nonStreamQueue.push(textResponse('ok'));
		const { options } = makeOptions({
			workingDir: '/tmp/wd',
			deepResearch: true,
			visionSupported: false
		});

		await runAgentLoop(options);

		expect(toolsMock.getToolSchemas).toHaveBeenCalledWith({
			hasWorkingDir: true,
			deepResearch: true,
			visionSupported: false,
			shellMode: false,
			codeMode: false,
			codeReadOnly: false,
			codeRemote: false,
			interactive: false,
			subtask: false,
			harnessFeedback: false,
			hasSkills: false
		});
	});

	it('tells getToolSchemas when someone is there, which gates image generation', async () => {
		nonStreamQueue.push(textResponse('ok'));
		const { options } = makeOptions({ interactive: true });
		await runAgentLoop(options);
		expect(toolsMock.getToolSchemas).toHaveBeenCalledWith(
			expect.objectContaining({ interactive: true })
		);
	});
});

describe('runAgentLoop: malformed tool calls', () => {
	it('skips structured tool_calls with invalid JSON arguments without throwing', async () => {
		nonStreamQueue.push({
			content: null,
			finish_reason: 'tool_calls',
			tool_calls: [
				{ id: 'c1', type: 'function', function: { name: 'fetch_url', arguments: '{broken json' } }
			]
		});
		// The unparseable call resolves to zero tool calls, the response has no
		// content, so the loop falls through to the no-tools re-stream.
		streamQueue.push([contentChunk('Recovered.', 'stop')]);
		const { options, cb } = makeOptions();

		await expect(runAgentLoop(options)).resolves.toBeUndefined();

		expect(toolsMock.executeTool).not.toHaveBeenCalled();
		expect(streamedText(cb)).toBe('Recovered.');
		expect(cb.onComplete).toHaveBeenCalled();
		expect(cb.onError).not.toHaveBeenCalled();
	});

	it('pushes a corrective message when post-tool content carries a broken <tool_call>', async () => {
		nonStreamQueue.push(
			toolCallResponse([{ id: 'c1', name: 'fetch_url', args: '{"url":"https://a.dev"}' }]),
			textResponse('<tool_call>{"name": broken</tool_call>'),
			textResponse('Done.')
		);
		const { options, cb } = makeOptions();

		await runAgentLoop(options);

		const third = nonStreamSnapshots[2];
		const corrective = third.find(
			(m) =>
				m.role === 'user' &&
				typeof m.content === 'string' &&
				m.content.includes('malformed or incomplete tool call')
		);
		expect(corrective).toBeDefined();
		expect(streamedText(cb)).toBe('Done.');
		expect(cb.onComplete).toHaveBeenCalled();
	});
});

describe('runAgentLoop: abort handling', () => {
	it('throws AbortError immediately when the signal is already aborted', async () => {
		const controller = new AbortController();
		controller.abort();
		const { options, cb } = makeOptions({ signal: controller.signal });

		await expect(runAgentLoop(options)).rejects.toMatchObject({ name: 'AbortError' });
		expect(api.chatCompletion).not.toHaveBeenCalled();
		expect(cb.onComplete).not.toHaveBeenCalled();
	});

	it('rethrows an AbortError raised mid-stream and does not call onComplete', async () => {
		nonStreamQueue.push(textResponse(null, 'stop'));
		api.chatCompletionStream.mockImplementation(() =>
			(async function* () {
				yield contentChunk('Hel');
				throw new DOMException('Aborted', 'AbortError');
			})()
		);
		const { options, cb } = makeOptions();

		await expect(runAgentLoop(options)).rejects.toMatchObject({ name: 'AbortError' });
		// What streamed before the abort still reached the UI.
		expect(streamedText(cb)).toBe('Hel');
		expect(cb.onComplete).not.toHaveBeenCalled();
	});

	it('aborting during a hung tool call rejects with AbortError (raceWithAbort)', async () => {
		const controller = new AbortController();
		nonStreamQueue.push(
			toolCallResponse([{ id: 'c1', name: 'fetch_url', args: '{"url":"https://a.dev"}' }])
		);
		toolsMock.executeTool.mockImplementation(() => {
			queueMicrotask(() => controller.abort());
			return new Promise(() => {}); // tool never settles
		});
		const { options, cb } = makeOptions({ signal: controller.signal });

		await expect(runAgentLoop(options)).rejects.toMatchObject({ name: 'AbortError' });
		expect(cb.onToolStart).toHaveBeenCalledWith(
			expect.objectContaining({ id: 'c1', name: 'fetch_url' })
		);
		expect(cb.onToolEnd).not.toHaveBeenCalled();
		expect(cb.onComplete).not.toHaveBeenCalled();
	});
});

describe('runAgentLoop: tool failures', () => {
	it('treats an error-string tool result as a normal tool message and continues', async () => {
		nonStreamQueue.push(
			toolCallResponse([{ id: 'c1', name: 'fs_read_text', args: '{"path":"missing.txt"}' }]),
			textResponse('That file does not exist.')
		);
		toolsMock.executeTool.mockResolvedValue({ result: 'Error: no such file: missing.txt' });
		const { options, cb } = makeOptions({ workingDir: '/tmp/wd' });

		await runAgentLoop(options);

		const second = nonStreamSnapshots[1];
		expect(second).toContainEqual({
			role: 'tool',
			tool_call_id: 'c1',
			content: 'Error: no such file: missing.txt'
		});
		expect(streamedText(cb)).toBe('That file does not exist.');
		expect(cb.onComplete).toHaveBeenCalled();
		expect(cb.onError).not.toHaveBeenCalled();
	});

	it('propagates a rejected executeTool to the caller (chat store owns the catch)', async () => {
		nonStreamQueue.push(
			toolCallResponse([{ id: 'c1', name: 'fetch_url', args: '{"url":"https://a.dev"}' }])
		);
		toolsMock.executeTool.mockRejectedValue(new Error('tool exploded'));
		const { options, cb } = makeOptions();

		await expect(runAgentLoop(options)).rejects.toThrow('tool exploded');
		expect(cb.onComplete).not.toHaveBeenCalled();
		expect(cb.onToolEnd).not.toHaveBeenCalled();
	});
});

describe('runAgentLoop: recovery nudges', () => {
	it('nudges "Continue." when a post-tool response is truncated at max_tokens', async () => {
		nonStreamQueue.push(
			toolCallResponse([{ id: 'c1', name: 'fetch_url', args: '{"url":"https://a.dev"}' }]),
			textResponse('Partial ans', 'length'),
			textResponse('Full answer.')
		);
		const { options, cb } = makeOptions();

		await runAgentLoop(options);

		const third = flattenText(nonStreamSnapshots[2]);
		expect(third).toContain('Partial ans');
		expect(third).toContain('Continue.');
		expect(streamedText(cb)).toBe('Full answer.');
		expect(cb.onComplete).toHaveBeenCalled();
	});

	it('tells a model whose write was truncated how to proceed, not just to retry', async () => {
		// A truncated tool call is refused, never salvaged. The retry nudge has to
		// carry real guidance: chunking is now blocked (a second write to the same
		// path replaces the first), so a file too large to emit whole can only be
		// changed with fs_edit_text. Without that pointer the model burns both
		// retries re-emitting the same oversized call.
		nonStreamQueue.push(
			{
				content:
					'<function=fs_write_text><parameter=path>big.md<parameter=content># Title\nstart of a very long file that gets cut off mid-sen',
				finish_reason: 'length'
			},
			textResponse('Understood.')
		);
		const { options } = makeOptions();

		await runAgentLoop(options);

		const nudge = flattenText(nonStreamSnapshots[1]).join('\n');
		expect(nudge).toContain('was not run');
		expect(nudge).toContain('Nothing was written');
		// The two things that make the guidance actionable rather than circular.
		expect(nudge).toContain('fs_edit_text');
		expect(nudge).toContain('replaces the first');
	});

	it('pushes the diversity nudge after a web_search turn that fetched no pages', async () => {
		nonStreamQueue.push(
			toolCallResponse([{ id: 'c1', name: 'web_search', args: '{"query":"x"}' }]),
			textResponse('Here is my thinly sourced answer.'),
			toolCallResponse([{ id: 'c2', name: 'fetch_url', args: '{"url":"https://a.dev"}' }]),
			textResponse('Properly sourced answer.')
		);
		const { options, cb } = makeOptions();

		await runAgentLoop(options);

		const third = nonStreamSnapshots[2];
		const nudge = third.find(
			(m) =>
				m.role === 'user' &&
				typeof m.content === 'string' &&
				m.content.includes('You MUST now call fetch_url')
		);
		expect(nudge).toBeDefined();
		// Marked as an automatic check, so the answer is not addressed to a
		// user who never saw it ("Thanks for the catch…").
		expect(String(nudge?.content).endsWith(NUDGE_NOTE)).toBe(true);
		// The model self-corrected with a real fetch on iteration 3, so the
		// fourth call carries its sourced result and the turn completes.
		const fourth = nonStreamSnapshots[3];
		expect(fourth).toContainEqual({
			role: 'tool',
			tool_call_id: 'c2',
			content: '[Source: https://a.dev]\n\nok'
		});
		expect(streamedText(cb)).toBe('Properly sourced answer.');
		expect(cb.onComplete).toHaveBeenCalled();
	});

	it('lets a skill run with /name decide how much to research', async () => {
		nonStreamQueue.push(
			toolCallResponse([{ id: 'c1', name: 'web_search', args: '{"query":"x"}' }]),
			textResponse('The skill says one search is enough.')
		);
		const { options, cb } = makeOptions({
			messages: [
				{
					role: 'user',
					content: '<skill_content name="weather">\nbody\n</skill_content>\n\n/weather Oslo'
				}
			]
		});

		await runAgentLoop(options);

		expect(nonStreamSnapshots).toHaveLength(2);
		expect(streamedText(cb)).toBe('The skill says one search is enough.');
	});

	it('fires narrate-recovery when the model answers a nudge with prose instead of a tool call', async () => {
		nonStreamQueue.push(
			toolCallResponse([{ id: 'c1', name: 'web_search', args: '{"query":"x"}' }]),
			textResponse('My answer.'), // → diversity nudge, arms narrate-recovery
			textResponse('I will now fetch two more pages.'), // narration, no tool_calls
			textResponse('Actual final answer.')
		);
		const { options, cb } = makeOptions();

		await runAgentLoop(options);

		const fourth = nonStreamSnapshots[3];
		const recovery = fourth.find(
			(m) =>
				m.role === 'user' &&
				typeof m.content === 'string' &&
				m.content.includes('did not actually emit a tool_calls block')
		);
		expect(recovery).toBeDefined();
		expect(streamedText(cb)).toBe('Actual final answer.');
		expect(cb.onComplete).toHaveBeenCalled();
	});

	it('nudges the model to actually write the file when it hallucinates a write', async () => {
		nonStreamQueue.push(
			textResponse('I have written report.pdf to your folder.'),
			toolCallResponse([{ id: 'c1', name: 'fs_write_document', args: '{"path":"report.pdf"}' }]),
			textResponse('Saved to report.pdf.')
		);
		toolsMock.executeTool.mockResolvedValue({ result: 'Wrote report.pdf' });
		const { options, cb } = makeOptions({ workingDir: '/tmp/wd', expectsFileOutput: true });

		await runAgentLoop(options);

		const second = nonStreamSnapshots[1];
		const nudge = second.find(
			(m) =>
				m.role === 'user' &&
				typeof m.content === 'string' &&
				m.content.includes('You have not emitted an fs_write_* tool call this turn')
		);
		expect(nudge).toBeDefined();
		// The nudge must not assert anything about disk state — it never checks,
		// and the claim is false whenever a turn correctly has nothing to write.
		expect(nudge?.content).not.toContain('does not exist on disk');
		expect(toolsMock.executeTool).toHaveBeenCalledWith(
			'fs_write_document',
			{ path: 'report.pdf' },
			expect.anything()
		);
		expect(streamedText(cb)).toBe('Saved to report.pdf.');
		expect(cb.onComplete).toHaveBeenCalled();
	});

	it('does not interrupt a clarifying question with the file-write nudge', async () => {
		nonStreamQueue.push(textResponse('Which sections should the report include?'));
		const { options, cb } = makeOptions({ workingDir: '/tmp/wd', expectsFileOutput: true });

		await runAgentLoop(options);

		// A second call would mean the nudge interrupted the question.
		expect(api.chatCompletion).toHaveBeenCalledTimes(1);
		expect(streamedText(cb)).toBe('Which sections should the report include?');
		expect(cb.onComplete).toHaveBeenCalled();
	});
});

describe('runAgentLoop: max iterations and degraded output', () => {
	it('runs the final synthesis without tools once maxIterations is exhausted', async () => {
		nonStreamQueue.push(
			toolCallResponse([{ id: 'c1', name: 'fetch_url', args: '{"url":"https://a.dev"}' }]),
			toolCallResponse([{ id: 'c2', name: 'fetch_url', args: '{"url":"https://b.dev"}' }])
		);
		streamQueue.push([contentChunk('Summary of findings.', 'stop')]);
		const maxIterations = 2;
		const { options, cb } = makeOptions({ maxIterations });

		await runAgentLoop(options);

		// The cap: exactly maxIterations tool checks, then the synthesis.
		expect(api.chatCompletion).toHaveBeenCalledTimes(maxIterations);
		expect(api.chatCompletionStream).toHaveBeenCalled();
		// Final synthesis keeps the tools, so the prompt stays a cached prefix,
		// but may not call them.
		expect(streamTools[0]).toEqual(TOOL_SCHEMAS);
		expect(streamToolChoice[0]).toBe('none');
		const last = streamSnapshots[0][streamSnapshots[0].length - 1];
		expect(last).toEqual({
			role: 'user',
			content: automaticCheck(
				'The research budget for this turn is spent and tools are switched off: a tool ' +
					'call now is discarded and the user sees nothing. Write your answer to the user ' +
					'as plain text now, from what you have found, and say what you could not confirm. ' +
					'Nothing more gets saved or changed this turn: claim only the changes your ' +
					'earlier tool calls made, and name what is still to do.'
			)
		});
		expect(streamedText(cb)).toBe('Summary of findings.');
		// The turn was force-stopped by the iteration cap, not the model.
		expect(cb.onComplete).toHaveBeenCalledWith({ stopReason: 'max_iterations' });
	});

	describe('a file request that hits the cap without writing', () => {
		const writeTool: ToolDefinition = {
			type: 'function',
			function: { name: 'fs_write_document', description: 'Write a PDF', parameters: {} }
		};

		beforeEach(() => {
			toolsMock.getToolSchemas.mockReturnValue([...TOOL_SCHEMAS, writeTool]);
		});

		it('offers only the write tools for one call, then writes the answer', async () => {
			nonStreamQueue.push(
				toolCallResponse([{ id: 'c1', name: 'fetch_url', args: '{"url":"https://a.dev"}' }]),
				toolCallResponse([
					{
						id: 'c2',
						name: 'fs_write_document',
						args: '{"path":"ballot.pdf","content":"# Ballot"}'
					}
				])
			);
			streamQueue.push([contentChunk('Wrote ballot.pdf.', 'stop')]);
			const { options, cb } = makeOptions({
				maxIterations: 1,
				workingDir: '/tmp/wd',
				expectsFileOutput: true
			});

			await runAgentLoop(options);

			expect(api.chatCompletion).toHaveBeenCalledTimes(2);
			const writeCall = api.chatCompletion.mock.calls[1][0] as { tools?: ToolDefinition[] };
			expect(writeCall.tools).toEqual([writeTool]);
			expect(toolsMock.executeTool).toHaveBeenCalledWith(
				'fs_write_document',
				expect.anything(),
				expect.anything()
			);
			expect(streamedText(cb)).toBe('Wrote ballot.pdf.');
		});

		it('goes straight to the answer when a file was already written', async () => {
			nonStreamQueue.push(
				toolCallResponse([
					{
						id: 'c1',
						name: 'fs_write_document',
						args: '{"path":"ballot.pdf","content":"# Ballot"}'
					}
				])
			);
			toolsMock.executeTool.mockResolvedValue({ result: 'Wrote ballot.pdf' });
			streamQueue.push([contentChunk('Wrote ballot.pdf.', 'stop')]);
			const { options } = makeOptions({
				maxIterations: 1,
				workingDir: '/tmp/wd',
				expectsFileOutput: true
			});

			await runAgentLoop(options);

			expect(api.chatCompletion).toHaveBeenCalledTimes(1);
		});
	});

	it('retries the final synthesis without tools when the answer-only call is empty', async () => {
		// vLLM renders the tools under tool_choice 'none', drops the tool call
		// the model writes anyway, and streams nothing back.
		nonStreamQueue.push(
			toolCallResponse([{ id: 'c1', name: 'fetch_url', args: '{"url":"https://a.dev"}' }])
		);
		streamQueue.push([{ delta: {}, finish_reason: 'stop' }]);
		streamQueue.push([contentChunk('Summary of findings.', 'stop')]);
		const { options, cb } = makeOptions({ maxIterations: 1 });

		await runAgentLoop(options);

		expect(api.chatCompletionStream).toHaveBeenCalledTimes(2);
		expect(streamToolChoice[0]).toBe('none');
		expect(streamTools[1]).toBeUndefined();
		expect(streamToolChoice[1]).toBeUndefined();
		expect(streamedText(cb)).toBe('Summary of findings.');
		expect(cb.onComplete).toHaveBeenCalledTimes(1);
	});

	it('writes the forced final answer with reasoning off', async () => {
		nonStreamQueue.push(
			toolCallResponse([{ id: 'c1', name: 'fetch_url', args: '{"url":"https://a.dev"}' }])
		);
		streamQueue.push([contentChunk('Summary of findings.', 'stop')]);
		const settings = await import('#lib/stores/settings.ts');
		const kwargs = vi.mocked(settings.getChatTemplateKwargs);
		const { options } = makeOptions({ maxIterations: 1, thinkingEnabled: true });

		await runAgentLoop(options);

		// The tool-check call kept the turn's reasoning; the write-up turned it off.
		expect(kwargs.mock.calls[0][1]).toBe(true);
		expect(kwargs.mock.calls.at(-1)?.[1]).toBe(false);
		expect(vi.mocked(settings.getSamplingParams).mock.calls.at(-1)?.[1]).toMatchObject({
			thinkingEnabled: false
		});
	});

	it('re-streams a real answer when the post-tools response is thinking-only', async () => {
		// Regression: with thinking mode on, the API layer packs a
		// reasoning-only reply into a bare <think>...</think> string. That is
		// NOT a final answer — committing it directly ends the turn with no
		// reply, the "model stops before answering, I have to say continue"
		// bug. It must fall through to the tool-less re-stream instead.
		nonStreamQueue.push(
			toolCallResponse([{ id: 'c1', name: 'run_python', args: '{"code":"print(1)"}' }]),
			textResponse('<think>I now have enough to answer.</think>', 'stop')
		);
		streamQueue.push([contentChunk('Here is the real answer.', 'stop')]);
		const { options, cb } = makeOptions({ maxIterations: 5 });

		await runAgentLoop(options);

		expect(api.chatCompletionStream).toHaveBeenCalled();
		// Post-tools re-stream keeps the tool list (a cached prefix) but
		// forbids calling one, so the model answers.
		expect(streamTools[0]).toEqual(TOOL_SCHEMAS);
		expect(streamToolChoice[0]).toBe('none');
		expect(streamedText(cb)).toBe('Here is the real answer.');
		expect(cb.onComplete).toHaveBeenCalled();
	});

	describe('a post-tools re-stream that streams no content', () => {
		beforeEach(async () => {
			const settings = await import('#lib/stores/settings.ts');
			vi.mocked(settings.getChatTemplateKwargs).mockImplementation((_d, thinking) => ({
				enable_thinking: thinking ?? true
			}));
		});

		function emptyAnswerTurn(): void {
			nonStreamQueue.push(
				toolCallResponse([{ id: 'c1', name: 'run_python', args: '{"code":"print(1)"}' }]),
				textResponse('<think>I now have enough to answer.</think>', 'stop')
			);
			// Qwen 3.5 9B on llama.cpp: reasoning, then a stop with no text.
			streamQueue.push([{ delta: { reasoning_content: 'Let me answer.' }, finish_reason: 'stop' }]);
		}

		it('retries with the same tools and reasoning off, so the prompt stays cached', async () => {
			emptyAnswerTurn();
			streamQueue.push([contentChunk('Here is the real answer.', 'stop')]);
			const { options, cb } = makeOptions({ maxIterations: 5, thinkingEnabled: true });

			await runAgentLoop(options);

			// The tools come before the system text in the Qwen template, so
			// dropping them would make llama-server process the whole prompt again.
			expect(streamTools).toEqual([TOOL_SCHEMAS, TOOL_SCHEMAS]);
			expect(streamToolChoice).toEqual(['none', 'none']);
			expect(streamKwargs).toEqual([{ enable_thinking: true }, { enable_thinking: false }]);
			expect(streamSnapshots[1]).toEqual(streamSnapshots[0]);
			expect(streamedText(cb)).toBe('Here is the real answer.');
			expect(cb.onComplete).toHaveBeenCalledTimes(1);
		});

		it('drops the tools only when the reasoning-off retry is empty too', async () => {
			emptyAnswerTurn();
			streamQueue.push([{ delta: {}, finish_reason: 'stop' }]);
			streamQueue.push([contentChunk('Here is the real answer.', 'stop')]);
			const { options, cb } = makeOptions({ maxIterations: 5, thinkingEnabled: true });

			await runAgentLoop(options);

			expect(streamTools).toEqual([TOOL_SCHEMAS, TOOL_SCHEMAS, undefined]);
			expect(streamToolChoice[2]).toBeUndefined();
			expect(streamedText(cb)).toBe('Here is the real answer.');
			expect(cb.onComplete).toHaveBeenCalledTimes(1);
		});
	});

	it('uses the gentler wrap-up prompt for shell-mode max-iterations synthesis', async () => {
		nonStreamQueue.push(
			toolCallResponse([{ id: 'c1', name: 'fs_read_text', args: '{"path":"/var/log/syslog"}' }])
		);
		streamQueue.push([contentChunk('Wrap-up.', 'stop')]);
		const { options, cb } = makeOptions({ maxIterations: 1, shellMode: true });

		await runAgentLoop(options);

		const last = streamSnapshots[0][streamSnapshots[0].length - 1];
		expect(typeof last.content === 'string' && last.content.startsWith('Wrap up now')).toBe(true);
		expect(cb.onComplete).toHaveBeenCalled();
	});

	it('breaks to the final synthesis when post-tool output degrades to a bare URL', async () => {
		nonStreamQueue.push(
			toolCallResponse([{ id: 'c1', name: 'fetch_url', args: '{"url":"https://a.dev"}' }]),
			textResponse('https://a.dev/some-page')
		);
		streamQueue.push([contentChunk('Salvaged answer.', 'stop')]);
		const { options, cb } = makeOptions();

		await runAgentLoop(options);

		// Only two tool-check calls happened despite maxIterations defaulting
		// to 8 — the bare-URL response broke out of the loop early.
		expect(api.chatCompletion).toHaveBeenCalledTimes(2);
		expect(api.chatCompletionStream).toHaveBeenCalled();
		expect(streamedText(cb)).toBe('Salvaged answer.');
		// Broke out early on degraded output — reported distinctly from a cap hit.
		expect(cb.onComplete).toHaveBeenCalledWith({ stopReason: 'forced_stop' });
	});

	it('reports no forced stop reason when the model finishes on its own', async () => {
		nonStreamQueue.push(textResponse('All done.', 'stop'));
		const { options, cb } = makeOptions();

		await runAgentLoop(options);

		expect(cb.onComplete).toHaveBeenCalled();
		// Natural completion → onComplete called with no meta (no indicator shown).
		expect(cb.onComplete.mock.lastCall?.[0]).toBeUndefined();
	});
});

describe('runAgentLoop: blocked web reads grant free retries', () => {
	it('does not count a turn spent on a blocked (403) fetch against the budget', async () => {
		// maxIterations is 2, but the first two fetches are blocked by a 403, so
		// they must not consume the budget — the agent gets to try a third page
		// that succeeds and produces a real answer instead of being forced to
		// wrap up after two dead ends.
		nonStreamQueue.push(
			toolCallResponse([{ id: 'c1', name: 'fetch_url', args: '{"url":"https://a.dev"}' }]),
			toolCallResponse([{ id: 'c2', name: 'fetch_url', args: '{"url":"https://b.dev"}' }]),
			toolCallResponse([{ id: 'c3', name: 'fetch_url', args: '{"url":"https://c.dev"}' }]),
			textResponse('Answer sourced from c.dev.')
		);
		toolsMock.executeTool.mockImplementation(async (_name: string, args: { url: string }) => {
			if (args.url === 'https://c.dev') return { result: 'Readable page text.' };
			return { result: 'Failed to fetch URL: Fetch failed with status: 403 Forbidden' };
		});
		const { options, cb } = makeOptions({ maxIterations: 2 });

		await runAgentLoop(options);

		// All four model calls ran: two free (blocked) + the successful fetch +
		// the final answer. No max-iterations synthesis was needed.
		expect(api.chatCompletion).toHaveBeenCalledTimes(4);
		expect(api.chatCompletionStream).not.toHaveBeenCalled();
		expect(streamedText(cb)).toBe('Answer sourced from c.dev.');
		expect(cb.onComplete).toHaveBeenCalled();
		// Natural completion — not forced to wrap up.
		expect(cb.onComplete.mock.lastCall?.[0]).toBeUndefined();
	});

	it('caps free retries so a persistently blocked site still wraps up', async () => {
		// Every fetch is blocked. Free retries are capped at maxIterations, so the
		// loop runs maxIterations free + maxIterations counted passes and then
		// wraps up at the cap rather than looping forever.
		nonStreamQueue.push(
			...Array.from({ length: 4 }, (_, i) =>
				toolCallResponse([{ id: `c${i}`, name: 'fetch_url', args: `{"url":"https://x${i}.dev"}` }])
			)
		);
		streamQueue.push([contentChunk('Could not reach any source.', 'stop')]);
		toolsMock.executeTool.mockResolvedValue({
			result: 'Failed to fetch URL: Fetch failed with status: 403 Forbidden'
		});
		const maxIterations = 2;
		const { options, cb } = makeOptions({ maxIterations });

		await runAgentLoop(options);

		// maxIterations free retries + maxIterations counted ones, then the
		// forced final synthesis.
		expect(api.chatCompletion).toHaveBeenCalledTimes(2 * maxIterations);
		expect(api.chatCompletionStream).toHaveBeenCalled();
		expect(cb.onComplete).toHaveBeenCalledWith({ stopReason: 'max_iterations' });
	});

	it('counts a turn that mixed a blocked fetch with a successful tool call', async () => {
		// The fetch was blocked but the web_search succeeded — real progress was
		// made, so this turn is NOT a free retry: with a one-iteration budget it
		// exhausts the budget and wraps up. (A free retry would instead loop again
		// and exhaust the scripted queue.)
		nonStreamQueue.push(
			toolCallResponse([
				{ id: 's1', name: 'web_search', args: '{"query":"q"}' },
				{ id: 'f1', name: 'fetch_url', args: '{"url":"https://a.dev"}' }
			])
		);
		streamQueue.push([contentChunk('Wrapped up.', 'stop')]);
		toolsMock.executeTool.mockImplementation(async (name: string) => {
			if (name === 'web_search') return { result: '[{"title":"t","url":"https://a.dev"}]' };
			return { result: 'Failed to fetch URL: Fetch failed with status: 403 Forbidden' };
		});
		const { options, cb } = makeOptions({ maxIterations: 1 });

		await runAgentLoop(options);

		// The single mixed turn counted, exhausting the 1-iteration budget.
		expect(api.chatCompletion).toHaveBeenCalledTimes(1);
		expect(cb.onComplete).toHaveBeenCalledWith({ stopReason: 'max_iterations' });
	});
});

describe('runAgentLoop: forced-final tool terminus', () => {
	it('ends the turn on a SOLO forced-tool call', () => {
		// The runaway case: a model that keeps working and re-submitting after
		// its result call (~20 submits in one observed iteration) dies here.
		nonStreamQueue.push(
			toolCallResponse([{ id: 'c1', name: 'submit_thing', args: '{"ok":true}' }])
		);
		const { options, cb } = makeOptions({ forceFinalTool: 'submit_thing' });
		return runAgentLoop(options).then(() => {
			expect(api.chatCompletion).toHaveBeenCalledTimes(1);
			expect(cb.onComplete).toHaveBeenCalled();
		});
	});

	it('keeps going when the forced tool is BUNDLED with other work', async () => {
		// A real preflight bundled ask_user_question with a speculative
		// submit_preflight whose blocker text was its own to-do note; ending the
		// turn there failed the run on a verdict the model never meant. Bundled
		// calls execute, then the model must get a chance to act on the results.
		nonStreamQueue.push(
			toolCallResponse([
				{ id: 'c1', name: 'fetch_url', args: '{"url":"https://a.dev"}' },
				{ id: 'c2', name: 'submit_thing', args: '{"ok":false}' }
			]),
			toolCallResponse([{ id: 'c3', name: 'submit_thing', args: '{"ok":true}' }])
		);
		const { options, cb } = makeOptions({ forceFinalTool: 'submit_thing' });
		await runAgentLoop(options);
		// Second model call happened (the bundle did not end the turn); the
		// solo re-submit then did.
		expect(api.chatCompletion).toHaveBeenCalledTimes(2);
		expect(cb.onComplete).toHaveBeenCalled();
	});
});

describe('runAgentLoop: endTurnWhen', () => {
	it('ends the turn after a batch it accepts, with no further model call', async () => {
		nonStreamQueue.push(
			toolCallResponse([{ id: 'c1', name: 'fetch_url', args: '{"url":"https://a.dev"}' }]),
			toolCallResponse([{ id: 'c2', name: 'submit_thing', args: '{"ok":true}' }])
		);
		const endTurnWhen = vi.fn(async () => true);
		const { options, cb } = makeOptions({ forceFinalTool: 'submit_thing', endTurnWhen });
		await runAgentLoop(options);
		expect(api.chatCompletion).toHaveBeenCalledTimes(1);
		expect(endTurnWhen).toHaveBeenCalledWith([expect.objectContaining({ name: 'fetch_url' })]);
		expect(cb.onComplete).toHaveBeenCalled();
	});

	it('keeps going while it says no', async () => {
		nonStreamQueue.push(
			toolCallResponse([{ id: 'c1', name: 'fetch_url', args: '{"url":"https://a.dev"}' }]),
			toolCallResponse([{ id: 'c2', name: 'submit_thing', args: '{"ok":true}' }])
		);
		const endTurnWhen = vi.fn(() => false);
		const { options } = makeOptions({ forceFinalTool: 'submit_thing', endTurnWhen });
		await runAgentLoop(options);
		expect(api.chatCompletion).toHaveBeenCalledTimes(2);
		expect(endTurnWhen).toHaveBeenCalledTimes(1);
	});
});

describe('runAgentLoop: stopBeforeRound', () => {
	const fetch = (id: string) =>
		toolCallResponse([{ id, name: 'fetch_url', args: '{"url":"https://a.dev"}' }]);

	it('ends the turn as capped before the next model call, with no wrap-up call', async () => {
		nonStreamQueue.push(fetch('c1'), fetch('c2'), fetch('c3'));
		const stopBeforeRound = vi.fn().mockReturnValueOnce(false).mockReturnValue(true);
		const { options, cb } = makeOptions({ stopBeforeRound, maxIterations: 8 });
		await runAgentLoop(options);
		expect(api.chatCompletion).toHaveBeenCalledTimes(2);
		expect(api.chatCompletionStream).not.toHaveBeenCalled();
		expect(stopBeforeRound).toHaveBeenCalledTimes(2);
		expect(cb.onComplete).toHaveBeenCalledWith({ stopReason: 'capped' });
	});

	it('is not asked before the first call', async () => {
		nonStreamQueue.push(textResponse('Done.', 'stop'));
		const stopBeforeRound = vi.fn(() => true);
		const { options } = makeOptions({ stopBeforeRound });
		await runAgentLoop(options);
		expect(stopBeforeRound).not.toHaveBeenCalled();
	});
});

/**
 * The observability contract Phase 02 rests on. Autonomous-coding turns all
 * set `forceFinalTool`, and that path answers with ONE non-streaming call and
 * returns without ever reaching the final-synthesis stream — so a UI watching
 * only `onStreamChunk` sees nothing for the entire turn. That is why these
 * hooks exist and why they must fire off the non-streaming responses.
 */
describe('runAgentLoop: reasoning and call-stats reporting', () => {
	// The shape every path converges on: the API layer's
	// combineReasoningAndContent wraps a non-streamed response's reasoning in
	// <think> tags, and llama.cpp without --reasoning-format emits them inline
	// itself.
	const withReasoning = '<think>weighing the options</think>Hello there!';

	it('reports reasoning from a non-streaming answer', async () => {
		const usage = { prompt_tokens: 10, completion_tokens: 100, total_tokens: 110 };
		nonStreamQueue.push(textResponse(withReasoning, 'stop', usage));
		const { options, cb } = makeOptions();

		await runAgentLoop(options);

		expect(cb.onReasoning).toHaveBeenCalledWith('weighing the options');
		const stats = cb.onCallStats.mock.calls[0][0];
		expect(stats.reasoningChars).toBe('weighing the options'.length);
		expect(stats.answerChars).toBe('Hello there!'.length);
		// Apportioned by character ratio: 20 of 32 chars → ~63% of 100 tokens.
		expect(stats.reasoningTokens).toBe(63);
		expect(stats.reasoningMs).toBeLessThanOrEqual(stats.durationMs);
	});

	/**
	 * The character ratio is a proxy, and a stats card that marks every figure
	 * `~` when some are exact undersells the exact ones. OpenAI-shaped
	 * backends report the real split; prefer it and say so.
	 */
	it('prefers the backend-reported reasoning split over the estimate', async () => {
		const usage = {
			prompt_tokens: 10,
			completion_tokens: 100,
			total_tokens: 110,
			completion_tokens_details: { reasoning_tokens: 81 }
		};
		nonStreamQueue.push(textResponse(withReasoning, 'stop', usage));
		const { options, cb } = makeOptions();

		await runAgentLoop(options);

		const stats = cb.onCallStats.mock.calls[0][0];
		// 81, not the 63 the character ratio would have produced.
		expect(stats.reasoningTokens).toBe(81);
		expect(stats.reasoningExact).toBe(true);
	});

	it('falls back to the estimate when the backend reports no split', async () => {
		// llama.cpp never reports one, which is most local runs.
		const usage = { prompt_tokens: 10, completion_tokens: 100, total_tokens: 110 };
		nonStreamQueue.push(textResponse(withReasoning, 'stop', usage));
		const { options, cb } = makeOptions();

		await runAgentLoop(options);

		const stats = cb.onCallStats.mock.calls[0][0];
		expect(stats.reasoningTokens).toBe(63);
		expect(stats.reasoningExact).toBe(false);
	});

	it('reports the prompt tokens the call actually sent', async () => {
		const usage = { prompt_tokens: 4096, completion_tokens: 100, total_tokens: 4196 };
		nonStreamQueue.push(textResponse(withReasoning, 'stop', usage));
		const { options, cb } = makeOptions();

		await runAgentLoop(options);

		expect(cb.onCallStats.mock.calls[0][0].promptTokens).toBe(4096);
	});

	it('reports the forced-tool call, which is the whole turn', async () => {
		// Every autonomous-coding turn looks like this. Missing it would leave
		// a coding run with no reasoning and no stats at all.
		const usage = { prompt_tokens: 10, completion_tokens: 40, total_tokens: 50 };
		nonStreamQueue.push({
			content: '<think>the tests pass, submitting</think>',
			finish_reason: 'tool_calls',
			usage,
			tool_calls: [
				{
					id: 'c1',
					type: 'function' as const,
					function: { name: 'submit_thing', arguments: '{"ok":true}' }
				}
			]
		});
		const { options, cb } = makeOptions({ forceFinalTool: 'submit_thing' });

		await runAgentLoop(options);

		expect(api.chatCompletionStream).not.toHaveBeenCalled();
		expect(cb.onReasoning).toHaveBeenCalledWith('the tests pass, submitting');
		const stats = cb.onCallStats.mock.calls[0][0];
		// Reasoning-only content: the whole call was thinking.
		expect(stats.answerChars).toBe(0);
		expect(stats.reasoningTokens).toBe(40);
	});

	it('reports the extra call the forced-tool fallback makes', async () => {
		// When the model answers with prose instead of calling the forced tool,
		// the loop makes a SECOND call to pin it. That call is real inference —
		// unreported, its reasoning and cost would vanish from the step, and on
		// a forced-tool turn it is often the call that actually produces the
		// result.
		const usage = { prompt_tokens: 10, completion_tokens: 20, total_tokens: 30 };
		nonStreamQueue.push(
			// 1: prose, no tool call → triggers the fallback.
			textResponse('<think>first pass</think>I think we are done.', 'stop', usage),
			// 2: the forced call, with its own reasoning.
			{
				content: '<think>second pass</think>',
				finish_reason: 'tool_calls',
				usage,
				tool_calls: [
					{
						id: 'c1',
						type: 'function' as const,
						function: { name: 'submit_thing', arguments: '{"ok":true}' }
					}
				]
			}
		);
		const { options, cb } = makeOptions({ forceFinalTool: 'submit_thing' });

		await runAgentLoop(options);

		expect(cb.onReasoning).toHaveBeenCalledWith('first pass');
		expect(cb.onReasoning).toHaveBeenCalledWith('second pass');
		// One stats report per inference call; the fallback call is the one at risk.
		expect(cb.onCallStats).toHaveBeenCalledTimes(2);
	});

	it('reports the fallback call even when it yields no usable call', async () => {
		// This path returns early. Skipping the report there would drop the
		// reasoning that produced the dud, along with what it cost.
		const usage = { prompt_tokens: 10, completion_tokens: 8, total_tokens: 18 };
		nonStreamQueue.push(
			textResponse('<think>first pass</think>Still prose.', 'stop', usage),
			textResponse('<think>still no tool call</think>', 'stop', usage)
		);
		const { options, cb } = makeOptions({ forceFinalTool: 'submit_thing' });

		await runAgentLoop(options);

		expect(cb.onReasoning).toHaveBeenCalledWith('still no tool call');
		// One stats report per inference call, the dud fallback included.
		expect(cb.onCallStats).toHaveBeenCalledTimes(2);
	});

	it('reports reasoning delivered over the streaming channel', async () => {
		const usage = { prompt_tokens: 5, completion_tokens: 50, total_tokens: 55 };
		nonStreamQueue.push(textResponse(null, 'stop'));
		streamQueue.push([
			{ delta: { reasoning_content: 'let me think' }, finish_reason: null },
			contentChunk('Answer.'),
			{ delta: {}, finish_reason: 'stop' },
			usageChunk(usage)
		]);
		const { options, cb } = makeOptions();

		await runAgentLoop(options);

		// Folded through appendStreamDelta into the same <think> shape the
		// non-streaming path produces, so one splitter serves both.
		expect(cb.onReasoning).toHaveBeenCalledWith('let me think');
		const streamStats = cb.onCallStats.mock.calls.at(-1)![0];
		expect(streamStats.reasoningChars).toBe('let me think'.length);
		// The two-char separator both folders insert after `</think>` lands on
		// the answer side. Identical on the non-streaming path
		// (combineReasoningAndContent appends the same `\n\n`), so the two stay
		// comparable, and it is noise against a real response.
		expect(streamStats.answerChars).toBe('\n\nAnswer.'.length);
	});

	it('does not fire onReasoning for a response with none', async () => {
		nonStreamQueue.push(
			textResponse('Just an answer.', 'stop', {
				prompt_tokens: 5,
				completion_tokens: 3,
				total_tokens: 8
			})
		);
		const { options, cb } = makeOptions();

		await runAgentLoop(options);

		expect(cb.onReasoning).not.toHaveBeenCalled();
	});
});
