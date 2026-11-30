import { describe, it, expect, vi, beforeEach } from 'vitest';
import type { AgentLoopOptions } from '#lib/agent/loop.ts';

const mocks = vi.hoisted(() => ({
	runAgentLoop: vi.fn(),
	withInferenceSlot: vi.fn(),
	slot: { held: true, release: () => {}, reacquire: async () => {} },
	updateContextUsage: vi.fn(),
	stripToolCallArtifacts: vi.fn((s: string) => s.replace(/<tc>[\s\S]*?<\/tc>/g, ''))
}));

vi.mock('#lib/agent/loop.ts', () => ({
	runAgentLoop: mocks.runAgentLoop
}));

vi.mock('#lib/agent/inferenceQueue.svelte.ts', () => ({
	withInferenceSlot: mocks.withInferenceSlot
}));

vi.mock('#lib/stores/context.svelte.ts', () => ({
	updateContextUsage: mocks.updateContextUsage
}));

vi.mock('#lib/markdown.ts', () => ({
	stripToolCallArtifacts: mocks.stripToolCallArtifacts
}));

import { runShellTurn, type ShellTurnOptions } from '#lib/shell/runShellTurn.ts';
import type { ChatMessage } from '#lib/api.ts';

const messages: ChatMessage[] = [{ role: 'user', content: 'why is sshd down?' }];

function loopOptions(): AgentLoopOptions {
	return mocks.runAgentLoop.mock.calls[0][0] as AgentLoopOptions;
}

function chunk(content: string) {
	return { delta: { content } } as unknown as Parameters<AgentLoopOptions['onStreamChunk']>[0];
}

beforeEach(() => {
	mocks.runAgentLoop.mockReset();
	mocks.withInferenceSlot.mockReset();
	mocks.updateContextUsage.mockReset();
	mocks.stripToolCallArtifacts.mockClear();
	// Default pass-through gate: admit immediately and run the turn.
	mocks.withInferenceSlot.mockImplementation(
		async (opts: { onAdmitted?: () => void }, fn: (slot: unknown) => Promise<unknown>) => {
			opts.onAdmitted?.();
			return fn(mocks.slot);
		}
	);
});

describe('runShellTurn', () => {
	it('runs attended and passes a tool’s progress through', async () => {
		const onToolProgress = vi.fn();
		mocks.runAgentLoop.mockImplementationOnce(async (opts: AgentLoopOptions) => {
			opts.onToolProgress?.({ id: 't1', name: 'make_asset', arguments: {} }, 'Drawing… 3 s');
			opts.onComplete();
		});
		await runShellTurn({ messages, contextSize: 8192, onToolProgress });
		expect(loopOptions().interactive).toBe(true);
		expect(onToolProgress).toHaveBeenCalledWith(
			expect.objectContaining({ name: 'make_asset' }),
			'Drawing… 3 s'
		);
	});

	it('returns the assembled streamed text, stripped and trimmed', async () => {
		const deltas: string[] = [];
		mocks.runAgentLoop.mockImplementationOnce(async (opts: AgentLoopOptions) => {
			opts.onStreamChunk(chunk('sshd is '));
			opts.onStreamChunk(chunk('masked.<tc>{"name":"x"}</tc> \n'));
			opts.onComplete();
		});

		const result = await runShellTurn({
			messages,
			contextSize: 8192,
			onAssistantDelta: (full) => deltas.push(full)
		});

		expect(result.finalText).toBe('sshd is masked.');
		// Each delta reports the full accumulated text so far.
		expect(deltas).toEqual(['sshd is ', 'sshd is masked.<tc>{"name":"x"}</tc> \n']);
		expect(mocks.stripToolCallArtifacts).toHaveBeenCalled();
	});

	it('acquires the inference slot as the shell consumer and reports admission', async () => {
		const ctrl = new AbortController();
		const onTicket = vi.fn();
		const onAdmitted = vi.fn();
		const onRequeue = vi.fn();
		mocks.runAgentLoop.mockImplementationOnce(async (opts: AgentLoopOptions) => {
			opts.onComplete();
		});

		await runShellTurn({
			messages,
			contextSize: 4096,
			signal: ctrl.signal,
			onTicket,
			onAdmitted,
			onRequeue
		});

		expect(mocks.withInferenceSlot).toHaveBeenCalledTimes(1);
		const slotOpts = mocks.withInferenceSlot.mock.calls[0][0] as {
			consumer: string;
			signal?: AbortSignal;
			onTicket?: unknown;
			onAdmitted?: unknown;
			onRequeue?: unknown;
		};
		expect(slotOpts.consumer).toBe('shell');
		expect(slotOpts.signal).toBe(ctrl.signal);
		expect(slotOpts.onTicket).toBe(onTicket);
		expect(slotOpts.onRequeue).toBe(onRequeue);
		expect(onAdmitted).toHaveBeenCalledTimes(1);
		// The loop gets the slot, to give back while a long tool runs.
		expect(loopOptions().slot).toBe(mocks.slot);
	});

	it('builds shell-mode loop options with sane defaults', async () => {
		mocks.runAgentLoop.mockImplementationOnce(async (opts: AgentLoopOptions) => {
			opts.onComplete();
		});

		await runShellTurn({ messages, contextSize: 8192 });

		const opts = loopOptions();
		expect(opts.messages).toBe(messages);
		expect(opts.workingDir).toBeNull();
		expect(opts.shellMode).toBe(true);
		expect(opts.shellCwd).toBeNull();
		expect(opts.maxIterations).toBe(40);
		expect(opts.deepResearch).toBe(false);
		expect(opts.expectsFileOutput).toBe(false);
		expect(opts.visionSupported).toBe(true);
	});

	it('passes explicit maxIterations: null through as unlimited', async () => {
		mocks.runAgentLoop.mockImplementationOnce(async (opts: AgentLoopOptions) => {
			opts.onComplete();
		});

		await runShellTurn({ messages, contextSize: 8192, maxIterations: null });
		expect(loopOptions().maxIterations).toBeNull();
	});

	it('forwards explicit cwd, maxIterations, and signal', async () => {
		const ctrl = new AbortController();
		mocks.runAgentLoop.mockImplementationOnce(async (opts: AgentLoopOptions) => {
			opts.onComplete();
		});

		await runShellTurn({
			messages,
			contextSize: 8192,
			maxIterations: 3,
			cwd: '/home/tim',
			visionSupported: false,
			signal: ctrl.signal
		});

		const opts = loopOptions();
		expect(opts.shellCwd).toBe('/home/tim');
		expect(opts.maxIterations).toBe(3);
		expect(opts.visionSupported).toBe(false);
		expect(opts.signal).toBe(ctrl.signal);
	});

	it('wires usage updates into the context store with the turn context size', async () => {
		mocks.runAgentLoop.mockImplementationOnce(async (opts: AgentLoopOptions) => {
			opts.onUsageUpdate?.({ prompt_tokens: 100, completion_tokens: 20, total_tokens: 120 });
			opts.onComplete();
		});

		await runShellTurn({ messages, contextSize: 8192 });

		expect(mocks.updateContextUsage).toHaveBeenCalledWith(
			{ prompt_tokens: 100, completion_tokens: 20, total_tokens: 120 },
			8192
		);
	});

	it('forwards tool, stats, and context-managed callbacks', async () => {
		const onToolStart = vi.fn();
		const onToolEnd = vi.fn();
		const onCallStats = vi.fn();
		const onContextManaged = vi.fn();
		const call = { id: '1', name: 'fs_read_text', arguments: { path: '/etc/hosts' } };

		mocks.runAgentLoop.mockImplementationOnce(async (opts: AgentLoopOptions) => {
			opts.onToolStart(call as Parameters<AgentLoopOptions['onToolStart']>[0]);
			opts.onToolEnd(
				call as Parameters<AgentLoopOptions['onToolEnd']>[0],
				'file contents',
				undefined,
				[]
			);
			opts.onCallStats?.({
				durationMs: 1200,
				completionTokens: 42,
				promptTokens: 1200,
				reasoningChars: 0,
				answerChars: 100,
				reasoningTokens: 0,
				reasoningExact: false,
				reasoningMs: 0
			});
			opts.onContextManaged?.({ kind: 'trim' } as unknown as Parameters<
				NonNullable<AgentLoopOptions['onContextManaged']>
			>[0]);
			opts.onComplete();
		});

		await runShellTurn({
			messages,
			contextSize: 8192,
			onToolStart,
			onToolEnd,
			onCallStats,
			onContextManaged
		} as ShellTurnOptions);

		expect(onToolStart).toHaveBeenCalledWith(call);
		expect(onToolEnd).toHaveBeenCalledWith(call, 'file contents', undefined, []);
		expect(onCallStats).toHaveBeenCalledWith(
			expect.objectContaining({ durationMs: 1200, completionTokens: 42 })
		);
		expect(onContextManaged).toHaveBeenCalledWith({ kind: 'trim' });
	});

	it('rethrows an inference error reported by the loop after it settles', async () => {
		mocks.runAgentLoop.mockImplementationOnce(async (opts: AgentLoopOptions) => {
			opts.onStreamChunk(chunk('partial '));
			opts.onError(new Error('llama-server returned 500'));
		});

		await expect(runShellTurn({ messages, contextSize: 8192 })).rejects.toThrow(
			'llama-server returned 500'
		);
	});

	it('propagates an abort thrown mid-stream while the caller keeps the partial deltas', async () => {
		const deltas: string[] = [];
		mocks.runAgentLoop.mockImplementationOnce(async (opts: AgentLoopOptions) => {
			opts.onStreamChunk(chunk('checking journal'));
			throw new DOMException('Aborted', 'AbortError');
		});

		// The shell store catches this rejection and shows "Cancelled."; the
		// partial text it already received via onAssistantDelta is what
		// remains on screen as streamingContent until the catch clears it.
		await expect(
			runShellTurn({
				messages,
				contextSize: 8192,
				onAssistantDelta: (full) => deltas.push(full)
			})
		).rejects.toMatchObject({ name: 'AbortError' });

		expect(deltas).toEqual(['checking journal']);
	});

	it('threads Full-access options into the agent loop', async () => {
		mocks.runAgentLoop.mockImplementationOnce(async () => {});
		await runShellTurn({
			messages,
			contextSize: 8000,
			cwd: '/proj',
			sessionId: 7,
			codeMode: true,
			codeAutoApprove: true,
			thinkingEnabled: false,
			maxResponseTokens: 16384
		} as ShellTurnOptions);
		const opts = loopOptions();
		expect(opts.shellMode).toBe(true);
		expect(opts.codeMode).toBe(true);
		expect(opts.codeAutoApprove).toBe(true);
		expect(opts.thinkingEnabled).toBe(false);
		expect(opts.shellSessionId).toBe(7);
		expect(opts.shellCwd).toBe('/proj');
		expect(opts.maxResponseTokens).toBe(16384);
	});
});
