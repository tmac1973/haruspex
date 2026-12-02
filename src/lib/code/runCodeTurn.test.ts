import { describe, it, expect, vi, beforeEach } from 'vitest';
import type { AgentLoopOptions } from '#lib/agent/loop.ts';
import type { ChatMessage } from '#lib/api.ts';

const mocks = vi.hoisted(() => ({
	runAgentLoop: vi.fn(),
	withInferenceSlot: vi.fn(),
	slot: { held: true, release: () => {}, reacquire: async () => {} },
	shellProject: vi.fn(),
	prepareTurnSkills: vi.fn(),
	chatCompletion: vi.fn()
}));

vi.mock('#lib/api.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/api.ts')>()),
	chatCompletion: mocks.chatCompletion
}));

vi.mock('#lib/agent/loop.ts', () => ({ runAgentLoop: mocks.runAgentLoop }));
vi.mock('#lib/agent/inferenceQueue.svelte.ts', () => ({
	withInferenceSlot: mocks.withInferenceSlot
}));
vi.mock('#lib/skills/project.ts', () => ({ shellProject: mocks.shellProject }));
vi.mock('#lib/skills/turn.ts', () => ({
	prepareTurnSkills: mocks.prepareTurnSkills,
	skillsPromptSection: () => ''
}));
vi.mock('#lib/inference/descriptor.ts', () => ({
	resolveBackendDescriptor: () => ({ contextSize: 16384 })
}));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => ({
			codeMaxIterations: 33,
			codeMaxIterationsEnabled: true,
			codeAutoApprove: true,
			maxResponseTokensFileWrite: 12345,
			codeRunCommandTimeoutSecs: 30,
			imageModels: [],
			codeCustomSystemPrompt: ''
		}),
		getChatTemplateKwargs: () => ({})
	})
);

import {
	collectTurnMessages,
	runCodeTurn,
	STOPPED_CALL_RESULT,
	type CodeTurnOptions
} from '#lib/code/runCodeTurn.ts';
import { UNANSWERED_NOTICE } from '#lib/api.ts';

/** Append as the agent loop does: to `messages`, and reported to the caller. */
function add(o: AgentLoopOptions, ...ms: ChatMessage[]): void {
	for (const m of ms) {
		o.messages.push(m);
		o.onMessageAdded?.(m);
	}
}

function loopOptions(): AgentLoopOptions {
	return mocks.runAgentLoop.mock.calls[0][0] as AgentLoopOptions;
}

function chunk(content: string) {
	return { delta: { content } } as unknown as Parameters<AgentLoopOptions['onStreamChunk']>[0];
}

function opts(over: Partial<CodeTurnOptions> = {}): CodeTurnOptions {
	return {
		sessionId: 's1',
		root: '/proj',
		thread: [{ role: 'user', content: 'fix the test' }],
		backend: null,
		effort: null,
		signal: new AbortController().signal,
		takeSteering: () => [],
		...over
	};
}

const call = (id: string): ChatMessage => ({
	role: 'assistant',
	content: '',
	tool_calls: [{ id, type: 'function', function: { name: 'run_command', arguments: '{}' } }]
});
const result = (id: string): ChatMessage => ({ role: 'tool', tool_call_id: id, content: 'ok' });

beforeEach(() => {
	mocks.runAgentLoop.mockReset();
	mocks.withInferenceSlot
		.mockReset()
		.mockImplementation(
			async (o: { onAdmitted?: () => void }, fn: (slot: unknown) => Promise<unknown>) => {
				o.onAdmitted?.();
				return fn(mocks.slot);
			}
		);
	mocks.shellProject.mockReset().mockResolvedValue({ root: null, agentsMd: null });
	mocks.prepareTurnSkills.mockReset().mockResolvedValue({ catalog: [], projectRoot: null });
});

describe('runCodeTurn', () => {
	it("hands the session's helpers to the loop", async () => {
		mocks.runAgentLoop.mockImplementation(async (o: AgentLoopOptions) => o.onComplete());
		await runCodeTurn(opts({ helpers: ['three'] }));
		expect(loopOptions().codeHelpers).toEqual(['three']);
		await runCodeTurn(opts());
		// Unset: the ones switched on in Settings, which is not "none".
		expect((mocks.runAgentLoop.mock.calls[1][0] as AgentLoopOptions).codeHelpers).toBeNull();
	});

	it("hands the session's MCP server allowlist to the loop", async () => {
		mocks.runAgentLoop.mockImplementation(async (o: AgentLoopOptions) => o.onComplete());
		await runCodeTurn(opts({ mcpServers: ['mcp-godot'] }));
		expect(loopOptions().codeMcpServers).toEqual(['mcp-godot']);
		await runCodeTurn(opts());
		expect((mocks.runAgentLoop.mock.calls[1][0] as AgentLoopOptions).codeMcpServers).toBeNull();
	});

	it('runs the code profile in the project folder', async () => {
		mocks.runAgentLoop.mockImplementationOnce(async (o: AgentLoopOptions) => o.onComplete());
		const backend = { baseUrl: 'http://remote', modelId: 'm' };
		const onRequeue = vi.fn();
		await runCodeTurn(opts({ backend, effort: 'high', onRequeue }));
		const o = loopOptions();
		expect(o).toMatchObject({
			codeMode: true,
			shellMode: false,
			workingDir: '/proj',
			codeSessionId: 's1',
			interactive: true,
			backend,
			reasoningEffort: 'high',
			maxIterations: 33,
			maxResponseTokens: 12345,
			codeAutoApprove: true,
			contextSize: 16384
		});
		expect(mocks.withInferenceSlot.mock.calls[0][0]).toMatchObject({
			consumer: 'code',
			backend,
			onRequeue
		});
		// The loop gets the slot, to give back while a long tool runs.
		expect(o.slot).toBe(mocks.slot);
		// writeRoot is relative to the working dir; the absolute root refused every write.
		expect(o.writeRoot ?? null).toBeNull();
	});

	it('leads with the coding prompt for the folder', async () => {
		mocks.runAgentLoop.mockImplementationOnce(async (o: AgentLoopOptions) => o.onComplete());
		await runCodeTurn(opts());
		const [system, user] = loopOptions().messages;
		expect(system.role).toBe('system');
		expect(String(system.content)).toContain('Project folder: /proj');
		expect(user).toEqual({ role: 'user', content: 'fix the test' });
	});

	it('follows the global backend and effort when the session has none', async () => {
		mocks.runAgentLoop.mockImplementationOnce(async (o: AgentLoopOptions) => o.onComplete());
		await runCodeTurn(opts());
		expect(loopOptions().backend).toBeUndefined();
		expect(loopOptions().reasoningEffort).toBeNull();
	});

	it('returns the tool pairs and the answer', async () => {
		mocks.runAgentLoop.mockImplementationOnce(async (o: AgentLoopOptions) => {
			add(o, call('c1'), result('c1'));
			add(o, { role: 'user', content: 'nudge' });
			o.onStreamChunk(chunk('Fixed.'));
			o.onComplete({ stopReason: 'max_iterations' });
		});
		const res = await runCodeTurn(opts());
		expect(res.outcome).toBe('complete');
		expect(res.stopReason).toBe('max_iterations');
		expect(res.added).toEqual([call('c1'), result('c1'), { role: 'assistant', content: 'Fixed.' }]);
	});

	it('returns what the loop added even after the fit dropped old turns', async () => {
		mocks.runAgentLoop.mockImplementationOnce(async (o: AgentLoopOptions) => {
			// The context fit shrinks `messages` from the front, in place.
			o.messages.splice(1, 1);
			add(o, call('c1'), result('c1'));
			o.onStreamChunk(chunk('Fixed.'));
			o.onComplete();
		});
		const res = await runCodeTurn(
			opts({
				thread: [
					{ role: 'user', content: 'old question' },
					{ role: 'assistant', content: 'old answer' },
					{ role: 'user', content: 'fix the test' }
				]
			})
		);
		expect(res.added).toEqual([call('c1'), result('c1'), { role: 'assistant', content: 'Fixed.' }]);
	});

	it('streams tool rounds for display without adding them to the answer', async () => {
		const rounds: string[] = [];
		const answers: string[] = [];
		const onRoundStart = vi.fn();
		mocks.runAgentLoop.mockImplementationOnce(async (o: AgentLoopOptions) => {
			const live = { provisional: true as const };
			o.onToolRoundStart!();
			o.onStreamChunk({ delta: { reasoning_content: 'Check it.' }, finish_reason: null }, live);
			o.onStreamChunk({ delta: { content: 'Running the tests.' }, finish_reason: null }, live);
			add(o, call('c1'), result('c1'));
			o.onToolRoundStart!();
			o.onStreamChunk({ delta: { reasoning_content: 'Passed.' }, finish_reason: null }, live);
			o.onStreamChunk({ delta: { content: 'All green.' }, finish_reason: null }, live);
			// The loop then commits the last round's text, as without streaming.
			o.onStreamChunk({
				delta: { content: '<think>Passed.</think>\n\nAll green.' },
				finish_reason: 'stop'
			});
			o.onComplete();
		});
		const res = await runCodeTurn(
			opts({
				onRoundStart,
				onRoundDelta: (t) => rounds.push(t),
				onAssistantDelta: (t) => answers.push(t)
			})
		);
		expect(loopOptions().streamToolRounds).toBe(true);
		expect(onRoundStart).toHaveBeenCalledTimes(2);
		expect(rounds).toEqual([
			'<think>Check it.',
			'<think>Check it.</think>\n\nRunning the tests.',
			'<think>Passed.',
			'<think>Passed.</think>\n\nAll green.'
		]);
		expect(answers).toEqual(['<think>Passed.</think>\n\nAll green.']);
		expect(res.added).toEqual([
			call('c1'),
			result('c1'),
			{ role: 'assistant', content: '<think>Passed.</think>\n\nAll green.' }
		]);
	});

	it('keeps the text written with a batch of calls, and leads the batch with it once', async () => {
		const answers: string[] = [];
		const onToolStart = vi.fn();
		const said: ChatMessage = {
			role: 'assistant',
			content: 'The loop is off by one. Fixing it, then running it.',
			tool_calls: [
				{ id: 'w', type: 'function', function: { name: 'fs_edit_text', arguments: '{}' } },
				{ id: 'r', type: 'function', function: { name: 'run_command', arguments: '{}' } }
			]
		};
		mocks.runAgentLoop.mockImplementationOnce(async (o: AgentLoopOptions) => {
			const live = { provisional: true as const };
			o.onToolRoundStart!();
			o.onStreamChunk({ delta: { content: String(said.content) }, finish_reason: null }, live);
			// The loop pushes the calls' message, then starts them.
			add(o, said);
			o.onToolStart({ id: 'w', name: 'fs_edit_text', arguments: {} });
			o.onToolStart({ id: 'r', name: 'run_command', arguments: {} });
			add(o, result('w'), result('r'));
			o.onToolRoundStart!();
			o.onStreamChunk({ delta: { content: 'Fixed.' }, finish_reason: null }, live);
			o.onStreamChunk(chunk('Fixed.'));
			o.onComplete();
		});
		const res = await runCodeTurn(opts({ onToolStart, onAssistantDelta: (t) => answers.push(t) }));
		expect(onToolStart.mock.calls).toEqual([
			[{ id: 'w', name: 'fs_edit_text', arguments: {} }, said.content],
			[{ id: 'r', name: 'run_command', arguments: {} }, undefined]
		]);
		// Said once, on the calls' message; the answer is only the answer.
		expect(answers).toEqual(['Fixed.']);
		expect(res.added).toEqual([
			said,
			result('w'),
			result('r'),
			{ role: 'assistant', content: 'Fixed.' }
		]);
	});

	it('keeps steering in place after a round that said something', async () => {
		const queue = [{ text: 'use pnpm' }];
		const said: ChatMessage = { ...call('c1'), content: 'Installing first.' };
		mocks.runAgentLoop.mockImplementationOnce(async (o: AgentLoopOptions) => {
			const live = { provisional: true as const };
			o.onToolRoundStart!();
			o.onStreamChunk({ delta: { content: 'Installing first.' }, finish_reason: null }, live);
			add(o, said);
			o.onToolStart({ id: 'c1', name: 'run_command', arguments: {} });
			add(o, result('c1'));
			// The iteration boundary: steering goes in after the results.
			const steers = o.takeSteering!();
			for (const m of steers) add(o, { role: 'user', content: m.text });
			o.onSteering!(steers);
			// The loop's note asking for a reply, which the thread doesn't keep.
			add(o, { role: 'user', content: '(Haruspex: reply to it.)' });
			o.onToolRoundStart!();
			o.onStreamChunk({ delta: { content: 'Switched.' }, finish_reason: null }, live);
			o.onStreamChunk(chunk('Switched to pnpm.'));
			o.onComplete();
		});
		const res = await runCodeTurn(opts({ takeSteering: () => queue.splice(0) }));
		expect(res.added).toEqual([
			said,
			result('c1'),
			{ role: 'user', content: 'use pnpm' },
			{ role: 'assistant', content: 'Switched to pnpm.' }
		]);
	});

	it('passes steering through and keeps it in the thread', async () => {
		const queue = [{ text: 'use pnpm' }];
		const onSteering = vi.fn();
		mocks.runAgentLoop.mockImplementationOnce(async (o: AgentLoopOptions) => {
			o.onStreamChunk(chunk('Running npm. '));
			const steers = o.takeSteering!();
			add(o, { role: 'assistant', content: 'Running npm.' });
			for (const m of steers) add(o, { role: 'user', content: m.text });
			o.onSteering!(steers);
			o.onStreamChunk(chunk('Switched to pnpm.'));
			o.onComplete();
		});
		const res = await runCodeTurn(opts({ takeSteering: () => queue.splice(0), onSteering }));
		expect(onSteering).toHaveBeenCalledWith([{ text: 'use pnpm' }]);
		expect(queue).toEqual([]);
		expect(res.added).toEqual([
			{ role: 'assistant', content: 'Running npm.' },
			{ role: 'user', content: 'use pnpm' },
			{ role: 'assistant', content: 'Switched to pnpm.' }
		]);
	});

	it('hands back steering the model never saw', async () => {
		mocks.runAgentLoop.mockImplementationOnce(async (o: AgentLoopOptions) =>
			o.onComplete({ stopReason: 'forced_stop', undeliveredSteering: [{ text: 'also lint' }] })
		);
		const res = await runCodeTurn(opts());
		expect(res.undeliveredSteering).toEqual([{ text: 'also lint' }]);
	});

	it('returns what a stopped turn finished, without throwing', async () => {
		const abort = new AbortController();
		mocks.runAgentLoop.mockImplementationOnce(async (o: AgentLoopOptions) => {
			add(o, call('c1'), result('c1'), call('c2'));
			o.onStreamChunk(chunk('Half an ans'));
			abort.abort();
			o.onComplete({
				stopReason: 'complete',
				aborted: true,
				undeliveredSteering: [{ text: 'wait' }]
			});
			throw new DOMException('Aborted', 'AbortError');
		});
		const res = await runCodeTurn(opts({ signal: abort.signal }));
		expect(res.outcome).toBe('aborted');
		expect(res.undeliveredSteering).toEqual([{ text: 'wait' }]);
		expect(res.added).toEqual([
			call('c1'),
			result('c1'),
			call('c2'),
			{ role: 'tool', tool_call_id: 'c2', content: STOPPED_CALL_RESULT },
			{ role: 'assistant', content: 'Half an ans' }
		]);
	});

	it('records the call a stop killed, so the next turn does not run it again', async () => {
		const abort = new AbortController();
		mocks.runAgentLoop.mockImplementationOnce(async (o: AgentLoopOptions) => {
			add(o, call('c1'));
			abort.abort();
			throw new DOMException('Aborted', 'AbortError');
		});
		const thread: ChatMessage[] = [{ role: 'user', content: "Run 'sleep 45'" }];
		const res = await runCodeTurn(opts({ thread, signal: abort.signal }));
		expect(res.added).toEqual([
			call('c1'),
			{ role: 'tool', tool_call_id: 'c1', content: STOPPED_CALL_RESULT }
		]);

		mocks.runAgentLoop.mockImplementationOnce(async (o: AgentLoopOptions) => o.onComplete());
		const next = [...thread, ...res.added, { role: 'user' as const, content: 'What next?' }];
		await runCodeTurn(opts({ thread: next }));
		const sent = (mocks.runAgentLoop.mock.calls[1][0] as AgentLoopOptions).messages;
		expect(sent.slice(-3, -1)).toEqual(res.added);
		expect(String(sent.at(-1)?.content)).toContain(UNANSWERED_NOTICE);
	});

	it('reports a failed turn in its result', async () => {
		mocks.runAgentLoop.mockImplementationOnce(async (o: AgentLoopOptions) => {
			o.onError(new Error('server went away'));
		});
		const res = await runCodeTurn(opts());
		expect(res).toMatchObject({ outcome: 'error', error: 'server went away', added: [] });
	});

	it('reports the trusted project it used', async () => {
		const agentsMd = { files: ['AGENTS.md'], text: 'rules', truncated: false, totalBytes: 5 };
		mocks.shellProject.mockResolvedValueOnce({ root: '/proj', agentsMd });
		mocks.runAgentLoop.mockImplementationOnce(async (o: AgentLoopOptions) => o.onComplete());
		const onProject = vi.fn();
		await runCodeTurn(opts({ onProject }));
		expect(mocks.shellProject).toHaveBeenCalledWith('/proj');
		expect(onProject).toHaveBeenCalledWith({ root: '/proj', agentsMd });
		expect(mocks.prepareTurnSkills).toHaveBeenCalledWith(
			expect.objectContaining({ projectRoot: '/proj', codeMode: true })
		);
	});
});

describe('collectTurnMessages', () => {
	const both: ChatMessage = {
		role: 'assistant',
		content: '',
		tool_calls: [
			{ id: 'a', type: 'function', function: { name: 'x', arguments: '{}' } },
			{ id: 'b', type: 'function', function: { name: 'x', arguments: '{}' } }
		]
	};

	it('drops a call whose results are not all in, with its partial results', () => {
		expect(collectTurnMessages([both, result('a')], new Set(), null)).toEqual([]);
	});

	it('keeps a stopped call, answering what had not returned as stopped', () => {
		expect(collectTurnMessages([both, result('a')], new Set(), 'Half', true)).toEqual([
			both,
			result('a'),
			{ role: 'tool', tool_call_id: 'b', content: STOPPED_CALL_RESULT },
			{ role: 'assistant', content: 'Half' }
		]);
	});

	it('drops loop nudges and appends the answer', () => {
		const nudge: ChatMessage = { role: 'user', content: 'Continue.' };
		const echo: ChatMessage = { role: 'assistant', content: 'cut off' };
		expect(collectTurnMessages([echo, nudge], new Set(), 'done')).toEqual([
			{ role: 'assistant', content: 'done' }
		]);
	});
});

describe('runCodeTurn compaction', () => {
	/** `n` turns of about 2.5K estimated tokens each, ending with a new request. */
	function longThread(n: number): ChatMessage[] {
		const out: ChatMessage[] = [];
		for (let i = 0; i < n; i++) {
			out.push({ role: 'user', content: `request ${i} ` + 'u'.repeat(3000) });
			out.push(call(`c${i}`), { role: 'tool', tool_call_id: `c${i}`, content: 'r'.repeat(3000) });
			out.push({ role: 'assistant', content: `answer ${i} ` + 'a'.repeat(3000) });
		}
		out.push({ role: 'user', content: 'and now?' });
		return out;
	}

	beforeEach(() => {
		mocks.chatCompletion.mockReset().mockResolvedValue({ content: 'The summary.' });
		mocks.runAgentLoop.mockImplementation(async (o: AgentLoopOptions) => o.onComplete());
	});

	it("summarises older turns in the turn's slot, then sends the summary and the rest", async () => {
		const thread = longThread(8);
		const events: string[] = [];
		mocks.chatCompletion.mockImplementation(async () => {
			events.push('summary');
			return { content: 'The summary.' };
		});
		mocks.runAgentLoop.mockImplementation(async (o: AgentLoopOptions) => {
			events.push('loop');
			o.onComplete();
		});
		const onCompacted = vi.fn();
		const compacting: boolean[] = [];
		await runCodeTurn(opts({ thread, onCompacted, onCompacting: (a) => compacting.push(a) }));
		// Every summary call (a 16K window takes it in chunks), then the turn.
		expect(events.at(-1)).toBe('loop');
		expect(events.slice(0, -1).every((e) => e === 'summary')).toBe(true);
		expect(events.length).toBeGreaterThan(1);
		expect(mocks.withInferenceSlot).toHaveBeenCalledTimes(1);
		expect(compacting).toEqual([true, false]);
		const saved = onCompacted.mock.calls[0][0];
		expect(saved.summary).toBe('The summary.');
		expect(thread[saved.at].role).toBe('user');
		const sent = loopOptions().messages;
		expect(sent.filter((m) => m.role === 'system')).toHaveLength(1);
		expect(String(sent[0].content)).toContain('The summary.');
		expect(sent.slice(1)).toEqual(thread.slice(saved.at));
	});

	it('sends a saved summary without making another', async () => {
		const thread = longThread(2);
		await runCodeTurn(
			opts({ thread, compaction: { at: 4, summary: 'Earlier.', summarizedAt: 1 } })
		);
		expect(mocks.chatCompletion).not.toHaveBeenCalled();
		const sent = loopOptions().messages;
		expect(String(sent[0].content)).toContain('Earlier.');
		expect(sent.slice(1)).toEqual(thread.slice(4));
	});

	it('compacts on what the server last counted, for the same window only', async () => {
		// Small by estimate, so only the reported prompt can call for it.
		const thread = longThread(2);
		await runCodeTurn(opts({ thread, lastUsage: { promptTokens: 15000, contextSize: 99999 } }));
		expect(mocks.chatCompletion).not.toHaveBeenCalled();
		mocks.runAgentLoop.mockClear();
		await runCodeTurn(opts({ thread, lastUsage: { promptTokens: 15000, contextSize: 16384 } }));
		expect(mocks.chatCompletion).toHaveBeenCalled();
	});

	it('runs the turn on the whole thread when summarising fails', async () => {
		mocks.chatCompletion.mockRejectedValue(new Error('500'));
		const thread = longThread(8);
		const onCompacted = vi.fn();
		const res = await runCodeTurn(opts({ thread, onCompacted }));
		expect(res.outcome).toBe('complete');
		expect(onCompacted).not.toHaveBeenCalled();
		expect(loopOptions().messages.slice(1)).toEqual(thread);
	});

	it('stops the turn when stopped while summarising', async () => {
		const abort = new AbortController();
		mocks.chatCompletion.mockImplementation(async () => {
			abort.abort();
			throw new DOMException('Aborted', 'AbortError');
		});
		const res = await runCodeTurn(opts({ thread: longThread(8), signal: abort.signal }));
		expect(res.outcome).toBe('aborted');
		expect(mocks.runAgentLoop).not.toHaveBeenCalled();
	});
});

describe('runCodeTurn delegation hint', () => {
	it('tells the model to delegate a message with several numbered asks, alongside any notice', async () => {
		mocks.runAgentLoop.mockImplementation(async (o: AgentLoopOptions) => o.onComplete());
		const text = 'Do these:\n1. review the loop\n2. list magic numbers\n3. find untested modules';
		await runCodeTurn(
			opts({ thread: [{ role: 'user', content: text }], notice: 'Another session edited a.ts.' })
		);
		const opening = String(loopOptions().messages.at(-1)?.content);
		expect(opening).toContain('Another session edited a.ts.');
		expect(opening).toContain('This message lists 3 separate asks');
		expect(opening).toContain(text);
	});

	it('says the turn before ended unanswered, after a stop left a request standing', async () => {
		mocks.runAgentLoop.mockImplementation(async (o: AgentLoopOptions) => o.onComplete());
		const thread: ChatMessage[] = [
			{ role: 'user', content: 'run the build' },
			{ role: 'user', content: 'what does stats.js export?' }
		];
		await runCodeTurn(opts({ thread }));
		const opening = String(loopOptions().messages.at(-1)?.content);
		expect(opening).toContain(UNANSWERED_NOTICE);
		expect(opening).toContain('what does stats.js export?');
	});

	it('says nothing of the turn before when it was answered', async () => {
		mocks.runAgentLoop.mockImplementation(async (o: AgentLoopOptions) => o.onComplete());
		const thread: ChatMessage[] = [
			{ role: 'user', content: 'run the build' },
			{ role: 'assistant', content: 'Done.' },
			{ role: 'user', content: 'fix the test' }
		];
		await runCodeTurn(opts({ thread }));
		expect(String(loopOptions().messages.at(-1)?.content)).toBe('fix the test');
	});

	it('says nothing for an ordinary message', async () => {
		mocks.runAgentLoop.mockImplementation(async (o: AgentLoopOptions) => o.onComplete());
		await runCodeTurn(opts());
		expect(String(loopOptions().messages.at(-1)?.content)).toBe('fix the test');
	});
});
