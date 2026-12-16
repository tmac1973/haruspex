import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import {
	parseSSE,
	unansweredNotice,
	UNANSWERED_NOTICE,
	chatCompletion,
	chatCompletionStream,
	ApiError,
	mergeLeadingSystemMessages
} from '#lib/api.ts';
import type { ChatMessage } from '#lib/api.ts';
import { clearDebugLogs, getDebugLogs, setVerbosePayloads } from '#lib/debugLog.ts';
import { resetOpenRouterProviderSlugs } from '#lib/openrouter.ts';
import { countImages, resetImageLimits } from '#lib/imageLimit.ts';
import {
	PINNED_RATE_LIMIT_DELAYS_MS,
	setRateLimitWaitListener,
	type RateLimitWait
} from '#lib/rateLimitWait.ts';

// The browser path: the real module, so isTauri() is false (vitest.setup.ts mocks it).
vi.unmock('@tauri-apps/api/core');

// Mock the settings module so resolveChatEndpoint (via resolveBackendDescriptor)
// sees the backend we want. vi.hoisted ensures the mock fns are available when
// the hoisted vi.mock factory runs. The descriptor resolver also reads
// getActiveLocalModelFilename for local model-family detection.
const { getSettingsMock, getApiKeyValueMock } = vi.hoisted(() => ({
	getSettingsMock: vi.fn<() => { inferenceBackend: Record<string, unknown> }>(() => ({
		inferenceBackend: { mode: 'local' }
	})),
	getApiKeyValueMock: vi.fn<() => string | undefined>(() => undefined)
}));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		getSettings: getSettingsMock,
		getApiKeyValue: getApiKeyValueMock,
		getActiveLocalModelFilename: () => ''
	})
);

// restoreAllMocks leaves vi.fn() mocks alone: put back the local backend and
// the missing key the OpenRouter cases swap in.
beforeEach(() => {
	getSettingsMock.mockReset();
	getApiKeyValueMock.mockReset();
});

afterEach(() => {
	vi.unstubAllGlobals();
});

// Helper to create a ReadableStream from SSE text
function createSSEStream(chunks: string[]): ReadableStream<Uint8Array> {
	const encoder = new TextEncoder();
	let index = 0;
	return new ReadableStream({
		pull(controller) {
			if (index < chunks.length) {
				controller.enqueue(encoder.encode(chunks[index]));
				index++;
			} else {
				controller.close();
			}
		}
	});
}

function createMockResponse(chunks: string[], status = 200): Response {
	return {
		ok: status >= 200 && status < 300,
		status,
		body: createSSEStream(chunks),
		text: async () => 'error',
		json: async () => ({})
	} as unknown as Response;
}

describe('parseSSE', () => {
	it('parses a single complete chunk', async () => {
		const response = createMockResponse([
			'data: {"choices":[{"delta":{"content":"Hello"},"finish_reason":null}]}\n\ndata: [DONE]\n\n'
		]);

		const chunks = [];
		for await (const chunk of parseSSE(response)) {
			chunks.push(chunk);
		}

		expect(chunks).toHaveLength(1);
		expect(chunks[0].delta.content).toBe('Hello');
		expect(chunks[0].finish_reason).toBeNull();
	});

	it("keeps llama-server's prompt timings, on a choice chunk or a usage-only one", async () => {
		const response = createMockResponse([
			'data: {"choices":[{"delta":{},"finish_reason":"stop"}],"timings":{"cache_n":900,"prompt_n":100,"prompt_ms":250.5,"predicted_n":7}}\n\n',
			'data: {"choices":[],"usage":{"prompt_tokens":1000,"completion_tokens":7,"total_tokens":1007},"timings":{"cache_n":900,"prompt_n":100}}\n\n',
			'data: {"choices":[],"timings":{"predicted_n":7}}\n\n',
			'data: [DONE]\n\n'
		]);
		const chunks = [];
		for await (const chunk of parseSSE(response)) chunks.push(chunk);
		expect(chunks[0].timings).toEqual({ cache_n: 900, prompt_n: 100, prompt_ms: 250.5 });
		expect(chunks[1].usage?.prompt_tokens).toBe(1000);
		expect(chunks[1].timings).toEqual({ cache_n: 900, prompt_n: 100 });
		// Timings with none of the prompt fields carry nothing worth a chunk.
		expect(chunks).toHaveLength(2);
	});

	it('reads `data:` with no space after the colon, and single-newline events', async () => {
		const response = createMockResponse([
			'data:{"choices":[{"delta":{"content":"a"},"finish_reason":null}]}\n',
			'data: {"choices":[{"delta":{"content":"b"},"finish_reason":null}]}\r\n',
			'data:[DONE]\n'
		]);
		const chunks = [];
		for await (const chunk of parseSSE(response)) chunks.push(chunk);
		expect(chunks.map((c) => c.delta.content)).toEqual(['a', 'b']);
	});

	it('handles data split across multiple reads', async () => {
		const response = createMockResponse([
			'data: {"choices":[{"delta":{"content":"Hel"}',
			',"finish_reason":null}]}\n\n',
			'data: {"choices":[{"delta":{"content":"lo"},"finish_reason":null}]}\n\n',
			'data: [DONE]\n\n'
		]);

		const chunks = [];
		for await (const chunk of parseSSE(response)) {
			chunks.push(chunk);
		}

		expect(chunks).toHaveLength(2);
		expect(chunks[0].delta.content).toBe('Hel');
		expect(chunks[1].delta.content).toBe('lo');
	});

	it('stops on [DONE]', async () => {
		const response = createMockResponse([
			'data: {"choices":[{"delta":{"content":"Hi"},"finish_reason":null}]}\n\n',
			'data: [DONE]\n\n',
			'data: {"choices":[{"delta":{"content":"should not appear"},"finish_reason":null}]}\n\n'
		]);

		const chunks = [];
		for await (const chunk of parseSSE(response)) {
			chunks.push(chunk);
		}

		expect(chunks).toHaveLength(1);
		expect(chunks[0].delta.content).toBe('Hi');
	});

	it('skips empty lines and non-data lines', async () => {
		const response = createMockResponse([
			'\n\n: comment\n\ndata: {"choices":[{"delta":{"content":"ok"},"finish_reason":null}]}\n\ndata: [DONE]\n\n'
		]);

		const chunks = [];
		for await (const chunk of parseSSE(response)) {
			chunks.push(chunk);
		}

		expect(chunks).toHaveLength(1);
		expect(chunks[0].delta.content).toBe('ok');
	});

	it('handles malformed JSON gracefully', async () => {
		const response = createMockResponse([
			'data: {bad json}\n\ndata: {"choices":[{"delta":{"content":"ok"},"finish_reason":null}]}\n\ndata: [DONE]\n\n'
		]);

		const chunks = [];
		for await (const chunk of parseSSE(response)) {
			chunks.push(chunk);
		}

		expect(chunks).toHaveLength(1);
		expect(chunks[0].delta.content).toBe('ok');
	});

	it('handles finish_reason "stop"', async () => {
		const response = createMockResponse([
			'data: {"choices":[{"delta":{"content":"done"},"finish_reason":"stop"}]}\n\ndata: [DONE]\n\n'
		]);

		const chunks = [];
		for await (const chunk of parseSSE(response)) {
			chunks.push(chunk);
		}

		expect(chunks).toHaveLength(1);
		expect(chunks[0].finish_reason).toBe('stop');
	});
});

describe('chatCompletionStream', () => {
	beforeEach(() => {
		vi.restoreAllMocks();
	});

	it('throws ApiError on connection failure after exhausting retries', async () => {
		vi.useFakeTimers();
		const fetchMock = vi.fn().mockRejectedValue(new TypeError('fetch failed'));
		vi.stubGlobal('fetch', fetchMock);

		const stream = chatCompletionStream({ messages: [] });
		const run = (async () => {
			// eslint-disable-next-line @typescript-eslint/no-unused-vars
			for await (const _chunk of stream) {
				// consume
			}
		})();
		const assertion = expect(run).rejects.toThrow(ApiError);
		await vi.runAllTimersAsync(); // flush the backoff delays between retries
		await assertion;
		// 1 initial attempt + 3 retries.
		expect(fetchMock).toHaveBeenCalledTimes(4);

		vi.useRealTimers();
		vi.unstubAllGlobals();
	});

	it('retries a 5xx response then throws Server error', async () => {
		vi.useFakeTimers();
		const fetchMock = vi.fn().mockResolvedValue({
			ok: false,
			status: 500,
			text: async () => 'Internal error'
		});
		vi.stubGlobal('fetch', fetchMock);

		const stream = chatCompletionStream({ messages: [] });
		const run = (async () => {
			// eslint-disable-next-line @typescript-eslint/no-unused-vars
			for await (const _chunk of stream) {
				// consume
			}
		})();
		const assertion = expect(run).rejects.toThrow('Server error');
		await vi.runAllTimersAsync();
		await assertion;
		expect(fetchMock).toHaveBeenCalledTimes(4);

		vi.useRealTimers();
		vi.unstubAllGlobals();
	});

	it('does not retry a 4xx response', async () => {
		const fetchMock = vi.fn().mockResolvedValue({
			ok: false,
			status: 400,
			text: async () => 'n_ctx exceeded'
		});
		vi.stubGlobal('fetch', fetchMock);

		const stream = chatCompletionStream({ messages: [] });
		await expect(async () => {
			// eslint-disable-next-line @typescript-eslint/no-unused-vars
			for await (const _chunk of stream) {
				// consume
			}
		}).rejects.toThrow('Server error');
		// Client errors are not transient — a single attempt, no retries.
		expect(fetchMock).toHaveBeenCalledTimes(1);

		vi.unstubAllGlobals();
	});

	/**
	 * #1053: vLLM refuses a prompt with more pictures than its cap, and a long
	 * Code turn piles up tool pictures past it. The request goes again with
	 * the newest pictures only, and the next request is cut before it is sent.
	 */
	it('resends with fewer pictures when the server names a cap, then remembers it', async () => {
		resetImageLimits();
		const refusal =
			'{"error":{"message":"OpenAIException - At most 2 image(s) may be provided in one prompt."}}';
		const sent: ChatMessage[][] = [];
		const fetchMock = vi.fn(async (_url: string, init: RequestInit) => {
			const messages = JSON.parse(init.body as string).messages as ChatMessage[];
			sent.push(messages);
			if (countImages(messages) > 2)
				return { ok: false, status: 400, text: async (): Promise<string> => refusal };
			return createMockResponse(['data: [DONE]\n\n']);
		});
		vi.stubGlobal('fetch', fetchMock);
		const picture = (url: string) => ({ type: 'image_url' as const, image_url: { url } });
		const messages: ChatMessage[] = [
			{ role: 'user', content: [picture('data:a'), picture('data:b'), picture('data:c')] }
		];

		const consume = async () => {
			// eslint-disable-next-line @typescript-eslint/no-unused-vars
			for await (const _chunk of chatCompletionStream({ messages })) {
				// consume
			}
		};
		await consume();
		expect(sent.map(countImages)).toEqual([3, 2]);
		const kept = (sent[1][0].content as { type: string }[]).filter((p) => p.type === 'image_url');
		expect(kept).toEqual([picture('data:b'), picture('data:c')]);

		await consume();
		expect(sent.map(countImages)).toEqual([3, 2, 2]);
		resetImageLimits();
	});

	it('does not resend when the pictures are already within the named cap', async () => {
		resetImageLimits();
		const fetchMock = vi.fn().mockResolvedValue({
			ok: false,
			status: 400,
			text: async () => 'At most 4 image(s) may be provided in one prompt.'
		});
		vi.stubGlobal('fetch', fetchMock);

		const stream = chatCompletionStream({ messages: [{ role: 'user', content: 'hi' }] });
		await expect(async () => {
			// eslint-disable-next-line @typescript-eslint/no-unused-vars
			for await (const _chunk of stream) {
				// consume
			}
		}).rejects.toThrow('At most 4 image');
		expect(fetchMock).toHaveBeenCalledTimes(1);
		resetImageLimits();
	});

	it('propagates AbortError', async () => {
		const abortError = new DOMException('Aborted', 'AbortError');
		vi.stubGlobal('fetch', vi.fn().mockRejectedValue(abortError));

		const stream = chatCompletionStream({ messages: [] });
		await expect(async () => {
			// eslint-disable-next-line @typescript-eslint/no-unused-vars
			for await (const _chunk of stream) {
				// consume
			}
		}).rejects.toThrow('Aborted');

		vi.unstubAllGlobals();
	});
});

describe('chatCompletion', () => {
	beforeEach(() => {
		vi.restoreAllMocks();
	});

	it('returns parsed response', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn().mockResolvedValue({
				ok: true,
				json: async () => ({
					choices: [
						{
							message: { content: 'Hello!', role: 'assistant' },
							finish_reason: 'stop'
						}
					]
				})
			})
		);

		const result = await chatCompletion({ messages: [] });
		expect(result.content).toBe('Hello!');
		expect(result.finish_reason).toBe('stop');

		vi.unstubAllGlobals();
	});

	/**
	 * A reply can echo an email or a tool result, and the debug log goes into
	 * the diagnostics bundle. Only its length is logged unless verbose
	 * payloads are on.
	 */
	it('logs the reply only by length unless verbose payloads are on', async () => {
		const reply = () => ({
			ok: true,
			json: async () => ({
				choices: [
					{ message: { content: 'Secret reply', role: 'assistant' }, finish_reason: 'stop' }
				]
			})
		});
		vi.stubGlobal(
			'fetch',
			vi.fn().mockImplementation(async () => reply())
		);
		clearDebugLogs();

		await chatCompletion({ messages: [] });
		const quiet = getDebugLogs().join('\n');
		expect(quiet).toContain('"content_len":12');
		expect(quiet).not.toContain('Secret reply');

		setVerbosePayloads(true);
		try {
			clearDebugLogs();
			await chatCompletion({ messages: [] });
			expect(getDebugLogs().join('\n')).toContain('Secret reply');
		} finally {
			setVerbosePayloads(false);
			vi.unstubAllGlobals();
		}
	});

	it('retries a transient 5xx then returns the recovered response', async () => {
		vi.useFakeTimers();
		// First attempt: router 500 (sidecar crashed). Second: healthy instance.
		const fetchMock = vi
			.fn()
			.mockResolvedValueOnce({ ok: false, status: 503, text: async () => 'restarting' })
			.mockResolvedValueOnce({
				ok: true,
				json: async () => ({
					choices: [
						{ message: { content: 'Recovered!', role: 'assistant' }, finish_reason: 'stop' }
					]
				})
			});
		vi.stubGlobal('fetch', fetchMock);

		const promise = chatCompletion({ messages: [] });
		await vi.runAllTimersAsync(); // flush the one backoff delay
		const result = await promise;
		expect(result.content).toBe('Recovered!');
		expect(fetchMock).toHaveBeenCalledTimes(2);

		vi.useRealTimers();
		vi.unstubAllGlobals();
	});

	it('throws ApiError when no choices returned', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn().mockResolvedValue({
				ok: true,
				json: async () => ({ choices: [] })
			})
		);

		await expect(chatCompletion({ messages: [] })).rejects.toThrow('No response from model');

		vi.unstubAllGlobals();
	});

	it('routes to the per-request backend override (url, model, auth)', async () => {
		const fetchMock = vi.fn().mockResolvedValue({
			ok: true,
			json: async () => ({
				choices: [{ message: { content: 'ok', role: 'assistant' }, finish_reason: 'stop' }]
			})
		});
		vi.stubGlobal('fetch', fetchMock);

		await chatCompletion({
			messages: [],
			backend: { baseUrl: 'http://compute:3000/', apiKey: 'sk-xyz', modelId: 'qwen3.5-27b' }
		});

		const [url, init] = fetchMock.mock.calls[0];
		// Trailing slash trimmed, /v1 suffix appended.
		expect(url).toBe('http://compute:3000/v1/chat/completions');
		const headers = init.headers as Record<string, string>;
		expect(headers['Authorization']).toBe('Bearer sk-xyz');
		expect(JSON.parse(init.body as string).model).toBe('qwen3.5-27b');

		vi.unstubAllGlobals();
	});

	it('omits the Authorization header when the override has no api key', async () => {
		const fetchMock = vi.fn().mockResolvedValue({
			ok: true,
			json: async () => ({
				choices: [{ message: { content: 'ok', role: 'assistant' }, finish_reason: 'stop' }]
			})
		});
		vi.stubGlobal('fetch', fetchMock);

		await chatCompletion({ messages: [], backend: { baseUrl: 'http://compute:3000' } });

		const [url, init] = fetchMock.mock.calls[0];
		expect(url).toBe('http://compute:3000/v1/chat/completions');
		expect((init.headers as Record<string, string>)['Authorization']).toBeUndefined();
		// Blank model id falls back to the 'default' placeholder.
		expect(JSON.parse(init.body as string).model).toBe('default');

		vi.unstubAllGlobals();
	});
});

describe('parseSSE — OpenRouter behaviors', () => {
	it('ignores : OPENROUTER PROCESSING comment keepalives', async () => {
		const response = createMockResponse([
			': OPENROUTER PROCESSING\n\n',
			'data: {"choices":[{"delta":{"content":"ok"},"finish_reason":null}]}\n\n',
			'data: [DONE]\n\n'
		]);
		const chunks = [];
		for await (const chunk of parseSSE(response)) chunks.push(chunk);
		expect(chunks).toHaveLength(1);
		expect(chunks[0].delta.content).toBe('ok');
	});

	it('surfaces a mid-stream error chunk with the error field', async () => {
		const response = createMockResponse([
			'data: {"choices":[{"delta":{"content":"partial"},"finish_reason":null}]}\n\n',
			'data: {"error":{"code":429,"message":"Rate limit","metadata":{"error_type":"rate_limit_exceeded"}},"choices":[{"delta":{},"finish_reason":"error"}]}\n\n',
			'data: [DONE]\n\n'
		]);
		const chunks = [];
		for await (const chunk of parseSSE(response)) chunks.push(chunk);
		expect(chunks).toHaveLength(2);
		expect(chunks[1].error?.code).toBe(429);
		expect(chunks[1].finish_reason).toBe('error');
	});

	it('records the provider that served each chunk, with the model asked for', async () => {
		const response = createMockResponse([
			'data: {"provider":"Google AI Studio","choices":[{"delta":{"content":"ok"},"finish_reason":null}]}\n\n',
			'data: [DONE]\n\n'
		]);
		const chunks = [];
		for await (const chunk of parseSSE(response, 'google/gemini-4-argon')) chunks.push(chunk);
		expect(chunks[0].served_by).toEqual({
			provider: 'Google AI Studio',
			model: 'google/gemini-4-argon'
		});
	});
});

describe('OpenRouter provider pin', () => {
	const MODEL = 'google/gemini-4-argon';
	const reasoningRound = (model = MODEL): ChatMessage => ({
		role: 'assistant',
		content: '',
		tool_calls: [
			{ id: 'c1', type: 'function', function: { name: 'fs_list_dir', arguments: '{}' } }
		],
		reasoning_details: [{ type: 'reasoning.encrypted', data: 'sig', id: 'c1' }],
		served_by: { provider: 'Google', model }
	});
	const thread = (round: ChatMessage): ChatMessage[] => [
		{ role: 'user', content: 'go' },
		round,
		{ role: 'tool', tool_call_id: 'c1', content: '[]' }
	];

	function useOpenRouter() {
		getApiKeyValueMock.mockReturnValue('sk-or-v1-test');
		getSettingsMock.mockReturnValue({
			inferenceBackend: {
				mode: 'remote',
				remoteBaseUrl: 'https://openrouter.ai/api',
				remoteApiKey: '',
				remoteServers: [
					{
						url: 'https://openrouter.ai/api',
						name: '',
						apiKeyId: 'key-test',
						hidden: true,
						models: {}
					}
				],
				remoteModelId: MODEL,
				remoteBackendKind: 'openrouter'
			}
		});
	}

	/** Answers the provider list and the chat; returns the chat bodies sent. */
	function stubFetch(): { bodies: Record<string, unknown>[]; urls: string[] } {
		const bodies: Record<string, unknown>[] = [];
		const urls: string[] = [];
		vi.stubGlobal(
			'fetch',
			vi.fn(async (url: string, init?: RequestInit) => {
				urls.push(url);
				if (url.endsWith('/v1/providers')) {
					return {
						ok: true,
						json: async () => ({ data: [{ name: 'Google', slug: 'google-vertex' }] })
					};
				}
				bodies.push(JSON.parse(init?.body as string));
				return {
					ok: true,
					json: async () => ({
						provider: 'Google',
						choices: [{ message: { content: 'ok', role: 'assistant' }, finish_reason: 'stop' }]
					})
				};
			})
		);
		return { bodies, urls };
	}

	beforeEach(() => resetOpenRouterProviderSlugs());

	it('pins the provider that wrote the reasoning, by its slug, with no fallback', async () => {
		useOpenRouter();
		const { bodies } = stubFetch();

		const result = await chatCompletion({ messages: thread(reasoningRound()) });

		expect(bodies[0].provider).toEqual({ order: ['google-vertex'], allow_fallbacks: false });
		expect(result.served_by).toEqual({ provider: 'Google', model: MODEL });
	});

	it('never sends served_by itself', async () => {
		useOpenRouter();
		const { bodies } = stubFetch();

		await chatCompletion({ messages: thread(reasoningRound()) });

		const sent = bodies[0].messages as ChatMessage[];
		expect(sent[1].served_by).toBeUndefined();
		expect(sent[1].reasoning_details).toHaveLength(1);
	});

	it("doesn't pin a thread whose reasoning came from another model", async () => {
		useOpenRouter();
		const { bodies, urls } = stubFetch();

		await chatCompletion({ messages: thread(reasoningRound('anthropic/claude-sonnet-4.5')) });

		expect(bodies[0].provider).toBeUndefined();
		expect(urls.some((u) => u.endsWith('/v1/providers'))).toBe(false);
	});

	it("doesn't pin a thread without reasoning_details", async () => {
		useOpenRouter();
		const { bodies } = stubFetch();

		await chatCompletion({ messages: [{ role: 'user', content: 'hi' }] });

		expect(bodies[0].provider).toBeUndefined();
	});

	it('guesses the slug when the provider list fails', async () => {
		useOpenRouter();
		const bodies: Record<string, unknown>[] = [];
		vi.spyOn(console, 'warn').mockImplementation(() => {});
		vi.stubGlobal(
			'fetch',
			vi.fn(async (url: string, init?: RequestInit) => {
				if (url.endsWith('/v1/providers')) return { ok: false, status: 503 };
				bodies.push(JSON.parse(init?.body as string));
				return {
					ok: true,
					json: async () => ({
						choices: [{ message: { content: 'ok', role: 'assistant' }, finish_reason: 'stop' }]
					})
				};
			})
		);
		const round = {
			...reasoningRound(),
			served_by: { provider: 'Google AI Studio', model: MODEL }
		};

		await chatCompletion({ messages: thread(round) });

		expect(bodies[0].provider).toEqual({ order: ['google-ai-studio'], allow_fallbacks: false });
	});

	describe('a 429 on the pinned provider', () => {
		const rateLimited = (retryAfter?: string) => ({
			ok: false,
			status: 429,
			text: async () => 'rate-limited upstream',
			headers: new Headers(retryAfter ? { 'retry-after': retryAfter } : {})
		});
		const ok = {
			ok: true,
			json: async () => ({
				choices: [{ message: { content: 'ok', role: 'assistant' }, finish_reason: 'stop' }]
			})
		};

		/** The chat fetch answers with `replies` in turn; the provider list always works. */
		function stubChat(...replies: object[]) {
			const chat = vi.fn();
			for (const r of replies) chat.mockResolvedValueOnce(r);
			vi.stubGlobal(
				'fetch',
				vi.fn(async (url: string) =>
					url.endsWith('/v1/providers')
						? {
								ok: true,
								json: async () => ({ data: [{ name: 'Google', slug: 'google-vertex' }] })
							}
						: chat()
				)
			);
			return chat;
		}

		let waits: RateLimitWait[];
		beforeEach(() => {
			useOpenRouter();
			waits = [];
			setRateLimitWaitListener((w) => waits.push(w));
			vi.useFakeTimers();
		});
		afterEach(() => {
			setRateLimitWaitListener(null);
			vi.useRealTimers();
		});

		it('waits longer than a transient retry, says so, and gets through', async () => {
			const chat = stubChat(...Array(4).fill(rateLimited()), ok);

			const run = chatCompletion({ messages: thread(reasoningRound()) });
			await vi.runAllTimersAsync();
			const result = await run;

			expect(result.content).toBe('ok');
			expect(chat).toHaveBeenCalledTimes(5);
			expect(waits.map((w) => w.delayMs)).toEqual(PINNED_RATE_LIMIT_DELAYS_MS.slice(0, 4));
			expect(waits[0]).toMatchObject({ provider: 'Google', wait: 1, waits: 6 });
		});

		it('follows Retry-After', async () => {
			stubChat(rateLimited('12'), ok);

			const run = chatCompletion({ messages: thread(reasoningRound()) });
			await vi.runAllTimersAsync();
			await run;

			expect(waits.map((w) => w.delayMs)).toEqual([12_000]);
		});

		it('gives up with a plain message once the waits are used up', async () => {
			const chat = stubChat(...Array(7).fill(rateLimited()));

			const run = chatCompletion({ messages: thread(reasoningRound()) });
			const assertion = expect(run).rejects.toThrow(
				'Google was still rate-limited after 2 min, and this conversation'
			);
			await vi.runAllTimersAsync();
			await assertion;
			expect(chat).toHaveBeenCalledTimes(7);
		});

		it('keeps the short retries for a request that is not pinned', async () => {
			const chat = stubChat(...Array(4).fill(rateLimited()));

			const run = chatCompletion({ messages: [{ role: 'user', content: 'hi' }] });
			const assertion = expect(run).rejects.toThrow('Server error');
			await vi.runAllTimersAsync();
			await assertion;
			expect(chat).toHaveBeenCalledTimes(4);
			expect(waits).toEqual([]);
		});
	});
});

describe('chatCompletion — OpenRouter', () => {
	beforeEach(() => {
		vi.restoreAllMocks();
		getApiKeyValueMock.mockReturnValue('sk-or-v1-test');
	});

	it('injects attribution headers and routes to openrouter.ai', async () => {
		getSettingsMock.mockReturnValue({
			inferenceBackend: {
				mode: 'remote',
				remoteBaseUrl: 'https://openrouter.ai/api',
				remoteApiKey: '',
				remoteServers: [
					{
						url: 'https://openrouter.ai/api',
						name: '',
						apiKeyId: 'key-test',
						hidden: true,
						models: {}
					}
				],
				remoteModelId: 'anthropic/claude-sonnet-4.5',
				remoteBackendKind: 'openrouter'
			}
		});
		const fetchMock = vi.fn().mockResolvedValue({
			ok: true,
			json: async () => ({
				choices: [{ message: { content: 'ok', role: 'assistant' }, finish_reason: 'stop' }]
			})
		});
		vi.stubGlobal('fetch', fetchMock);

		await chatCompletion({ messages: [] });

		const [url, init] = fetchMock.mock.calls[0];
		expect(url).toBe('https://openrouter.ai/api/v1/chat/completions');
		const headers = init.headers as Record<string, string>;
		expect(headers['Authorization']).toBe('Bearer sk-or-v1-test');
		expect(headers['HTTP-Referer']).toBe('https://github.com/tmac1973/haruspex');
		expect(headers['X-Title']).toBe('Haruspex');
		expect(JSON.parse(init.body as string).model).toBe('anthropic/claude-sonnet-4.5');
		// top_k / min_p / chat_template_kwargs should NOT be in the body.
		const body = JSON.parse(init.body as string);
		expect(body.top_k).toBeUndefined();
		expect(body.min_p).toBeUndefined();
		expect(body.chat_template_kwargs).toBeUndefined();

		vi.unstubAllGlobals();
	});

	it('captures reasoning_details from the response', async () => {
		getSettingsMock.mockReturnValue({
			inferenceBackend: {
				mode: 'remote',
				remoteBaseUrl: 'https://openrouter.ai/api',
				remoteApiKey: '',
				remoteServers: [
					{
						url: 'https://openrouter.ai/api',
						name: '',
						apiKeyId: 'key-test',
						hidden: true,
						models: {}
					}
				],
				remoteModelId: 'openai/o3',
				remoteBackendKind: 'openrouter'
			}
		});
		vi.stubGlobal(
			'fetch',
			vi.fn().mockResolvedValue({
				ok: true,
				json: async () => ({
					choices: [
						{
							message: {
								content: 'answer',
								role: 'assistant',
								reasoning: 'thinking…',
								reasoning_details: [{ type: 'reasoning.text', text: 'thinking…' }]
							},
							finish_reason: 'stop'
						}
					]
				})
			})
		);

		const result = await chatCompletion({ messages: [] });
		expect(result.reasoning_details).toHaveLength(1);
		expect(result.reasoning_details?.[0]).toEqual({ type: 'reasoning.text', text: 'thinking…' });

		vi.unstubAllGlobals();
	});

	it('includes the reasoning effort param when provided', async () => {
		getSettingsMock.mockReturnValue({
			inferenceBackend: {
				mode: 'remote',
				remoteBaseUrl: 'https://openrouter.ai/api',
				remoteApiKey: '',
				remoteServers: [
					{
						url: 'https://openrouter.ai/api',
						name: '',
						apiKeyId: 'key-test',
						hidden: true,
						models: {}
					}
				],
				remoteModelId: 'openai/o3',
				remoteBackendKind: 'openrouter'
			}
		});
		const fetchMock = vi.fn().mockResolvedValue({
			ok: true,
			json: async () => ({
				choices: [{ message: { content: 'ok', role: 'assistant' }, finish_reason: 'stop' }]
			})
		});
		vi.stubGlobal('fetch', fetchMock);

		await chatCompletion({ messages: [], reasoning: { effort: 'high' } });

		const body = JSON.parse((fetchMock.mock.calls[0][1] as RequestInit).body as string);
		expect(body.reasoning).toEqual({ effort: 'high' });

		vi.unstubAllGlobals();
	});
});

describe('mergeLeadingSystemMessages', () => {
	it('folds a thread-leading system note into the system prompt', () => {
		const merged = mergeLeadingSystemMessages([
			{ role: 'system', content: 'prompt' },
			{ role: 'system', content: '[moved here from Chat]' },
			{ role: 'user', content: 'hi' }
		]);
		expect(merged).toEqual([
			{ role: 'system', content: 'prompt\n\n[moved here from Chat]' },
			{ role: 'user', content: 'hi' }
		]);
	});

	it('collapses a run of three into one', () => {
		const merged = mergeLeadingSystemMessages([
			{ role: 'system', content: 'a' },
			{ role: 'system', content: 'b' },
			{ role: 'system', content: 'c' },
			{ role: 'user', content: 'hi' }
		]);
		expect(merged).toHaveLength(2);
		expect(merged[0].content).toBe('a\n\nb\n\nc');
	});

	it('leaves a thread with one system message untouched', () => {
		const messages: ChatMessage[] = [
			{ role: 'system', content: 'prompt' },
			{ role: 'user', content: 'hi' },
			{ role: 'assistant', content: 'there' }
		];
		expect(mergeLeadingSystemMessages(messages)).toEqual(messages);
	});

	it('does not mutate the input', () => {
		const messages: ChatMessage[] = [
			{ role: 'system', content: 'a' },
			{ role: 'system', content: 'b' }
		];
		mergeLeadingSystemMessages(messages);
		expect(messages).toHaveLength(2);
		expect(messages[0].content).toBe('a');
	});

	it('flattens multimodal content when folding', () => {
		const merged = mergeLeadingSystemMessages([
			{ role: 'system', content: [{ type: 'text', text: 'prompt' }] },
			{ role: 'system', content: 'note' }
		]);
		expect(merged[0].content).toBe('prompt\n\nnote');
	});
});

describe('unansweredNotice', () => {
	const user = (content: string): ChatMessage => ({ role: 'user', content });

	it('speaks up when the turn before ended on its own request', () => {
		expect(unansweredNotice([user('run the build'), user('what next?')])).toBe(UNANSWERED_NOTICE);
	});

	it('speaks up when the turn before ended on a tool result', () => {
		const thread: ChatMessage[] = [
			user('run the build'),
			{ role: 'tool', tool_call_id: 'c1', content: 'Stopped.' },
			user('what next?')
		];
		expect(unansweredNotice(thread)).toBe(UNANSWERED_NOTICE);
	});

	it('says nothing after an answer, on a first message, or when no turn opens', () => {
		expect(
			unansweredNotice([user('a'), { role: 'assistant', content: 'done' }, user('b')])
		).toBeNull();
		expect(unansweredNotice([user('a')])).toBeNull();
		expect(unansweredNotice([user('a'), { role: 'assistant', content: 'done' }])).toBeNull();
	});
});

describe('chatCompletion and a provider error', () => {
	const ended = {
		ok: true,
		json: async () => ({
			choices: [
				{
					message: { content: '', role: 'assistant' },
					finish_reason: 'error',
					error: { message: 'Upstream timed out' }
				}
			]
		})
	};
	const answered = {
		ok: true,
		json: async () => ({
			choices: [{ message: { content: 'Done.', role: 'assistant' }, finish_reason: 'stop' }]
		})
	};

	beforeEach(() => {
		vi.restoreAllMocks();
	});

	it('sends the request once more when the provider ends it with an error', async () => {
		const fetch = vi.fn().mockResolvedValueOnce(ended).mockResolvedValueOnce(answered);
		vi.stubGlobal('fetch', fetch);
		const result = await chatCompletion({ messages: [] });
		expect(result.content).toBe('Done.');
		expect(fetch).toHaveBeenCalledTimes(2);
		vi.unstubAllGlobals();
	});

	it('throws, naming the provider’s message, when it happens twice', async () => {
		vi.stubGlobal('fetch', vi.fn().mockResolvedValue(ended));
		await expect(chatCompletion({ messages: [] })).rejects.toThrow(
			"The model's provider ended the response with an error: Upstream timed out."
		);
		vi.unstubAllGlobals();
	});
});
