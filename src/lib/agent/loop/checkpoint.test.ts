import { describe, it, expect, vi, beforeEach } from 'vitest';
import type { ChatCompletionResponse, ChatMessage, StreamChunk, ToolDefinition } from '#lib/api.ts';
import type { HeldSlot } from '#lib/agent/inferenceQueue.svelte.ts';
import {
	runAgentLoop,
	type AgentLoopOptions,
	type CheckpointDecision,
	type CheckpointEvent,
	type CompletionMeta
} from '#lib/agent/loop.ts';
import { STUCK_CONTINUE_NUDGE, UNLIMITED_MAX_FREE_RETRIES } from '#lib/agent/loop/checkpoint.ts';
import { steeringNote } from '#lib/agent/loop/steeringQueue.ts';

const api = vi.hoisted(() => ({
	chatCompletion: vi.fn(),
	chatCompletionStream: vi.fn()
}));

const toolsMock = vi.hoisted(() => ({
	executeTool: vi.fn(),
	getToolSchemas: vi.fn(),
	coerceCallArguments: vi.fn((_name: string, args: Record<string, unknown>) => args)
}));

vi.mock('#lib/api.ts', async (importOriginal) => {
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
	{ type: 'function', function: { name: 'fs_read_text', description: '', parameters: {} } },
	{ type: 'function', function: { name: 'fetch_url', description: '', parameters: {} } }
];

function text(content: string): ChatCompletionResponse {
	return { content, finish_reason: 'stop' };
}

function toolCall(
	id: string,
	name = 'fs_read_text',
	args: Record<string, unknown> = { path: `${id}.ts` }
): ChatCompletionResponse {
	return {
		content: null,
		finish_reason: 'tool_calls',
		tool_calls: [{ id, type: 'function', function: { name, arguments: JSON.stringify(args) } }]
	};
}

let queue: ChatCompletionResponse[];
let sent: ChatMessage[][];

beforeEach(() => {
	queue = [];
	sent = [];
	toolsMock.getToolSchemas.mockReturnValue(TOOLS);
	toolsMock.executeTool.mockResolvedValue({ result: 'ok' });
	api.chatCompletion.mockImplementation(async (opts: { messages: ChatMessage[] }) => {
		sent.push(opts.messages.map((m) => ({ ...m })));
		return queue.shift() ?? text('done');
	});
	api.chatCompletionStream.mockImplementation(async function* (opts: {
		messages: ChatMessage[];
	}): AsyncGenerator<StreamChunk> {
		sent.push(opts.messages.map((m) => ({ ...m })));
		yield { delta: { content: 'wrapped' }, finish_reason: 'stop' };
	});
});

async function run(overrides: Partial<AgentLoopOptions> = {}) {
	const messages: ChatMessage[] = [{ role: 'user', content: 'start' }];
	let completedMeta: CompletionMeta | undefined;
	let completed = 0;
	const onSteering = vi.fn();
	const onError = vi.fn();

	await runAgentLoop({
		messages,
		onToolStart: () => {},
		onToolEnd: () => {},
		onStreamChunk: () => {},
		onComplete: (meta) => {
			completed++;
			completedMeta = meta;
		},
		onError,
		onSteering,
		...overrides
	});

	return { messages, completed, completedMeta, onSteering, onError };
}

describe('unlimited iterations (maxIterations: null)', () => {
	it('runs >15 productive tool iterations without pausing and finishes naturally', async () => {
		for (let i = 0; i < 16; i++) queue.push(toolCall(`c${i}`));
		queue.push(text('all done'));

		const onCheckpoint = vi.fn();
		const res = await run({ maxIterations: null, onCheckpoint });
		expect(onCheckpoint).not.toHaveBeenCalled();
		expect(res.completed).toBe(1);
		expect(res.completedMeta?.stopReason ?? 'complete').toBe('complete');
		expect(api.chatCompletion).toHaveBeenCalledTimes(17);
	});

	it('caps free retries for externally blocked web reads at UNLIMITED_MAX_FREE_RETRIES', async () => {
		toolsMock.executeTool.mockResolvedValue({ result: 'Failed to fetch: 403 Forbidden' });
		for (let i = 0; i < UNLIMITED_MAX_FREE_RETRIES + 5; i++) {
			queue.push(toolCall(`b${i}`, 'fetch_url', { url: `https://site-${i}.test` }));
		}
		queue.push(text('done'));

		// With null budget, blocked reads get UNLIMITED_MAX_FREE_RETRIES free retries
		// and subsequent blocked reads simply increment consumed (still under null budget),
		// completing cleanly without infinite looping or erroring.
		const res = await run({ maxIterations: null });
		expect(res.completed).toBe(1);
		expect(api.chatCompletion).toHaveBeenCalledTimes(UNLIMITED_MAX_FREE_RETRIES + 6);
	});
});

describe('step-limit checkpoint', () => {
	it('pauses with accurate stepIncrement across multiple pauses and resumes cleanly without wrap-up text', async () => {
		for (let i = 0; i < 7; i++) queue.push(toolCall(`c${i}`));
		queue.push(text('finished'));

		const events: CheckpointEvent[] = [];
		const onCheckpoint = vi.fn(async (ev: CheckpointEvent): Promise<CheckpointDecision> => {
			events.push(ev);
			return { action: 'continue' };
		});

		const res = await run({ maxIterations: 3, onCheckpoint });
		expect(events).toEqual([
			{ kind: 'step_limit', stepsTaken: 3, stepBudget: 3, stepIncrement: 3 },
			{ kind: 'step_limit', stepsTaken: 6, stepBudget: 6, stepIncrement: 3 }
		]);
		expect(api.chatCompletionStream).not.toHaveBeenCalled();
		expect(
			res.messages.some((m) => String(m.content).includes('budget for this turn is spent'))
		).toBe(false);
		expect(res.completed).toBe(1);
	});

	it('supports custom extraSteps and steering on continue', async () => {
		for (let i = 0; i < 4; i++) queue.push(toolCall(`c${i}`));
		queue.push(text('steered done'));

		const onCheckpoint = vi.fn(async (): Promise<CheckpointDecision> => ({
			action: 'continue',
			extraSteps: 5,
			steering: { text: 'focus on src/foo.ts' }
		}));

		const res = await run({ maxIterations: 2, onCheckpoint });
		expect(onCheckpoint).toHaveBeenCalledTimes(1);
		expect(res.onSteering).toHaveBeenCalledWith([{ text: 'focus on src/foo.ts' }]);
		expect(res.messages.some((m) => m.content === 'focus on src/foo.ts')).toBe(true);
		expect(res.messages.some((m) => m.content === steeringNote(1))).toBe(true);
	});

	it('lifts the cap for the rest of the turn when user picks unlimited', async () => {
		for (let i = 0; i < 8; i++) queue.push(toolCall(`c${i}`));
		queue.push(text('all done'));

		const onCheckpoint = vi.fn(async (): Promise<CheckpointDecision> => ({ action: 'unlimited' }));
		const res = await run({ maxIterations: 2, onCheckpoint });
		expect(onCheckpoint).toHaveBeenCalledTimes(1);
		expect(res.completed).toBe(1);
	});

	it('runs final synthesis with stopReason complete when user chooses wrap_up', async () => {
		queue.push(toolCall('c1'), toolCall('c2'));
		const onCheckpoint = vi.fn(async (): Promise<CheckpointDecision> => ({ action: 'wrap_up' }));

		const res = await run({ maxIterations: 2, onCheckpoint });
		expect(onCheckpoint).toHaveBeenCalledTimes(1);
		expect(api.chatCompletionStream).toHaveBeenCalledTimes(1);
		expect(res.completedMeta).toEqual({ stopReason: 'complete' });
	});

	it('releases slot before waiting and reacquires it before resuming', async () => {
		queue.push(toolCall('c1'), text('done'));
		const order: string[] = [];
		let held = true;
		const slot = {
			get held() {
				return held;
			},
			release: vi.fn(() => {
				order.push('release');
				held = false;
			}),
			reacquire: vi.fn(async () => {
				order.push('reacquire');
				held = true;
			})
		} as unknown as HeldSlot;

		const onCheckpoint = vi.fn(async (): Promise<CheckpointDecision> => {
			order.push('checkpoint');
			return { action: 'continue' };
		});

		await run({ maxIterations: 1, slot, onCheckpoint });
		// First reacquire is at the end of executeToolCalls; checkpoint sequence is release -> checkpoint -> reacquire
		const idx = order.indexOf('checkpoint');
		expect(order[idx - 1]).toBe('release');
		expect(order[idx + 1]).toBe('reacquire');
	});

	it('throws AbortError without calling onCheckpoint if already aborted, and aborts cleanly mid-wait', async () => {
		const ctrl = new AbortController();
		ctrl.abort();
		const onCheckpoint = vi.fn();
		await expect(
			run({ maxIterations: 1, signal: ctrl.signal, onCheckpoint })
		).rejects.toMatchObject({ name: 'AbortError' });
		expect(onCheckpoint).not.toHaveBeenCalled();

		const ctrl2 = new AbortController();
		queue.push(toolCall('c1'));
		const onCheckpoint2 = vi.fn(
			() =>
				new Promise<CheckpointDecision>(() => {
					ctrl2.abort();
				})
		);
		await expect(
			run({ maxIterations: 1, signal: ctrl2.signal, onCheckpoint: onCheckpoint2 })
		).rejects.toMatchObject({ name: 'AbortError' });
		expect(api.chatCompletionStream).not.toHaveBeenCalled();
	});
});

describe('stuckness checkpoint', () => {
	it('pauses on 3 identical calls, resets stuckness, and injects STUCK_CONTINUE_NUDGE on bare continue', async () => {
		queue.push(
			toolCall('c1', 'fs_read_text', { path: 'same.ts' }),
			toolCall('c2', 'fs_read_text', { path: 'same.ts' }),
			toolCall('c3', 'fs_read_text', { path: 'same.ts' }),
			toolCall('c4', 'fs_read_text', { path: 'other.ts' }),
			text('recovered')
		);

		const events: CheckpointEvent[] = [];
		const onCheckpoint = vi.fn(async (ev: CheckpointEvent): Promise<CheckpointDecision> => {
			events.push(ev);
			return { action: 'continue' };
		});

		const res = await run({ maxIterations: null, onCheckpoint });
		expect(events).toHaveLength(1);
		expect(events[0]).toMatchObject({ kind: 'stuck', reason: 'repeated_tool', stepsTaken: 3 });
		expect(res.messages.some((m) => String(m.content).includes(STUCK_CONTINUE_NUDGE))).toBe(true);
		expect(res.completed).toBe(1);
	});

	it('injects STUCK_CONTINUE_NUDGE when steering is empty whitespace, and skips it when steering is non-empty', async () => {
		// Empty steering falls back to STUCK_CONTINUE_NUDGE
		queue.push(
			toolCall('a1', 'fs_read_text', { path: 'same.ts' }),
			toolCall('a2', 'fs_read_text', { path: 'same.ts' }),
			toolCall('a3', 'fs_read_text', { path: 'same.ts' }),
			text('ok')
		);
		const resEmpty = await run({
			maxIterations: null,
			onCheckpoint: async () => ({ action: 'continue', steering: { text: '   ', images: [] } })
		});
		expect(resEmpty.messages.some((m) => String(m.content).includes(STUCK_CONTINUE_NUDGE))).toBe(
			true
		);

		// Non-empty steering replaces STUCK_CONTINUE_NUDGE
		queue.push(
			toolCall('b1', 'fs_read_text', { path: 'same.ts' }),
			toolCall('b2', 'fs_read_text', { path: 'same.ts' }),
			toolCall('b3', 'fs_read_text', { path: 'same.ts' }),
			text('ok')
		);
		const resSteered = await run({
			maxIterations: null,
			onCheckpoint: async () => ({ action: 'continue', steering: { text: 'try other.ts' } })
		});
		expect(resSteered.messages.some((m) => m.content === 'try other.ts')).toBe(true);
		expect(resSteered.messages.some((m) => String(m.content).includes(STUCK_CONTINUE_NUDGE))).toBe(
			false
		);
	});

	it('extends finite budget when stuckness triggers on the final step so no back-to-back step_limit pause occurs', async () => {
		queue.push(
			toolCall('c1', 'fs_read_text', { path: 'same.ts' }),
			toolCall('c2', 'fs_read_text', { path: 'same.ts' }),
			toolCall('c3', 'fs_read_text', { path: 'same.ts' }),
			toolCall('c4', 'fs_read_text', { path: 'other.ts' }),
			text('done')
		);

		const events: CheckpointEvent[] = [];
		const onCheckpoint = vi.fn(async (ev: CheckpointEvent): Promise<CheckpointDecision> => {
			events.push(ev);
			return { action: 'continue' };
		});

		const res = await run({ maxIterations: 3, onCheckpoint });
		// Only the stuckness pause fires; no immediate step_limit pause right after it.
		expect(events.map((e) => e.kind)).toEqual(['stuck']);
		expect(res.completed).toBe(1);
	});

	it('wraps up with stopReason complete when user picks wrap_up at a stuckness pause', async () => {
		queue.push(
			toolCall('c1', 'fs_read_text', { path: 'same.ts' }),
			toolCall('c2', 'fs_read_text', { path: 'same.ts' }),
			toolCall('c3', 'fs_read_text', { path: 'same.ts' })
		);
		const res = await run({
			maxIterations: null,
			onCheckpoint: async () => ({ action: 'wrap_up' })
		});
		expect(api.chatCompletionStream).toHaveBeenCalledTimes(1);
		expect(res.completedMeta).toEqual({ stopReason: 'complete' });
	});

	it('falls back to legacy max_iterations and forced_stop when onCheckpoint is omitted', async () => {
		queue.push(toolCall('c1'), toolCall('c2'));
		const capped = await run({ maxIterations: 2 });
		expect(capped.completedMeta).toEqual({ stopReason: 'max_iterations' });

		queue.push(
			toolCall('s1', 'fs_read_text', { path: 'x.ts' }),
			toolCall('s2', 'fs_read_text', { path: 'x.ts' }),
			toolCall('s3', 'fs_read_text', { path: 'x.ts' })
		);
		const stuck = await run({ maxIterations: 10 });
		expect(stuck.completedMeta).toEqual({ stopReason: 'forced_stop' });
	});
});
