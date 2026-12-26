import { beforeEach, describe, expect, it, vi } from 'vitest';

const mocks = vi.hoisted(() => ({
	chat_send_turn: vi.fn(),
	chat_steer_turn: vi.fn(),
	chat_cancel_turn: vi.fn(),
	chat_compact: vi.fn(),
	chat_turn_running: vi.fn(),
	notebook_chat_send: vi.fn(),
	db_get_conversation: vi.fn()
}));

vi.mock('#lib/ipc/rpc.ts', () => ({
	rpc: {
		chat_send_turn: mocks.chat_send_turn,
		chat_steer_turn: mocks.chat_steer_turn,
		chat_cancel_turn: mocks.chat_cancel_turn,
		chat_compact: mocks.chat_compact,
		chat_turn_running: mocks.chat_turn_running,
		notebook_chat_send: mocks.notebook_chat_send,
		db_get_conversation: mocks.db_get_conversation
	}
}));

import type { ChatMessage } from '#lib/api.ts';
import {
	adoptSaved,
	agentStopReason,
	awaitCoreTurn,
	CoreChatDriver,
	CoreTurnLostError,
	runLiveCoreChatTurn
} from '#lib/stores/chat/coreDriver.ts';
import type { CoreToolStepUpdate } from '#lib/stores/chat/coreDriver.ts';
import { __emitCoreEventForTest } from '#lib/stores/coreEventBridge.svelte.ts';

describe('CoreChatDriver', () => {
	beforeEach(() => {
		for (const fn of Object.values(mocks)) fn.mockReset();
	});

	it('streams concurrent conversations independently and reloads on TurnComplete', async () => {
		mocks.chat_send_turn
			.mockResolvedValueOnce({ conversationId: 'c1', turnId: 't1' })
			.mockResolvedValueOnce({ conversationId: 'c2', turnId: 't2' });
		mocks.db_get_conversation.mockResolvedValue({
			id: 'c1',
			title: 'Chat 1',
			messages: []
		});

		const reloads: string[] = [];
		const driver = new CoreChatDriver({
			onStateChange: () => {},
			onReloadConversation: (id) => reloads.push(id)
		});
		driver.start();

		await driver.sendChatTurn({ conversationId: 'c1', content: 'hi 1' });
		await driver.sendChatTurn({ conversationId: 'c2', content: 'hi 2' });

		__emitCoreEventForTest({
			type: 'tokenDelta',
			session_id: 'c1',
			turn_id: 't1',
			delta: 'Hello ',
			provisional: false
		});
		__emitCoreEventForTest({
			type: 'tokenDelta',
			session_id: 'c2',
			turn_id: 't2',
			delta: 'World',
			provisional: false
		});

		expect(driver.getState('c1').streamingText).toBe('Hello ');
		expect(driver.getState('c2').streamingText).toBe('World');

		__emitCoreEventForTest({
			type: 'turnComplete',
			session_id: 'c1',
			turn_id: 't1',
			stop_reason: 'stop'
		});
		await Promise.resolve();

		expect(driver.getState('c1').busy).toBe(false);
		expect(driver.getState('c2').busy).toBe(true);
		expect(reloads).toEqual(['c1']);

		driver.stop();
	});

	it('dispatches steering, cancellation, notebook turns, and resync reloads', async () => {
		mocks.chat_steer_turn.mockResolvedValueOnce(true);
		mocks.chat_cancel_turn.mockResolvedValueOnce(true);
		mocks.notebook_chat_send.mockResolvedValueOnce({
			conversationId: 'notebook-n1',
			turnId: 'nt1'
		});
		mocks.db_get_conversation.mockResolvedValue({
			id: 'notebook-n1',
			title: 'NB',
			messages: []
		});

		const reloads: string[] = [];
		const driver = new CoreChatDriver({
			onStateChange: () => {},
			onReloadConversation: (id) => reloads.push(id)
		});
		driver.start();

		expect(await driver.steerChatTurn('c1', 'focus on rust')).toBe(true);
		expect(await driver.cancelChatTurn('c1')).toBe(true);
		expect(await driver.sendNotebookTurn('n1', 'summarize')).toBe('nt1');

		__emitCoreEventForTest({ type: 'resyncRequired', last_seq: 99 });
		await Promise.resolve();

		expect(reloads).toContain('notebook-n1');
		driver.stop();
	});
});

describe('applyCoreToolStep', () => {
	it("labels a step core gave only its name with the window's label for the tool", async () => {
		const { applyCoreToolStep } = await import('#lib/stores/chat/coreDriver.ts');
		const { registerTool, unregisterTool } = await import('#lib/agent/tools/registry.ts');
		const name = 'mcp__srv1__browser_take_screenshot';
		registerTool({
			schema: { type: 'function', function: { name, description: '', parameters: {} } },
			execute: async () => ({ result: '' }),
			displayLabel: () => 'Take a screenshot · Playwright',
			category: 'mcp'
		});
		try {
			const bare = { stepId: 'a', toolName: name, status: 'running', label: name, detail: null };
			expect(applyCoreToolStep([], bare)[0].query).toBe('Take a screenshot · Playwright');
			const labelled = { ...bare, toolName: 'web_search', label: 'cats' };
			expect(applyCoreToolStep([], labelled)[0].query).toBe('cats');
		} finally {
			unregisterTool(name);
		}
	});

	it('shows a running step its progress line until the step is done', async () => {
		const { applyCoreToolStep } = await import('#lib/stores/chat/coreDriver.ts');
		const step = {
			stepId: 'p',
			toolName: 'generate_image',
			status: 'running',
			label: 'draw: a lighthouse',
			detail: null
		};
		let steps = applyCoreToolStep([], step);
		steps = applyCoreToolStep(steps, { ...step, status: 'progress', detail: 'Queued… 3 s' });
		expect(steps).toHaveLength(1);
		expect(steps[0].status).toBe('running');
		expect(steps[0].installStatus).toBe('Queued… 3 s');
		steps = applyCoreToolStep(steps, { ...step, status: 'done', detail: 'Image ready' });
		expect(steps[0].status).toBe('done');
		expect(steps[0].installStatus).toBeUndefined();
		// A line that arrives after the step ended, or for no step, changes nothing.
		const late = applyCoreToolStep(steps, { ...step, status: 'progress', detail: 'Drawing… 9 s' });
		expect(late).toBe(steps);
		const stray = { ...step, stepId: 'other', status: 'progress', detail: 'Drawing… 1 s' };
		expect(applyCoreToolStep(steps, stray)).toBe(steps);
	});

	it('shows the card of a task core started once the step is done', async () => {
		const { applyCoreToolStep } = await import('#lib/stores/chat/coreDriver.ts');
		const step = {
			stepId: 'v',
			toolName: 'generate_video',
			status: 'running',
			label: 'video: kite',
			detail: null,
			task: { taskId: 'video-1', label: 'Making Kite' }
		};
		expect(applyCoreToolStep([], step)[0].artifacts).toBeUndefined();
		const done = applyCoreToolStep([], { ...step, status: 'done', detail: 'Started.' });
		expect(done[0].artifacts).toEqual([{ kind: 'task', taskId: 'video-1', label: 'Making Kite' }]);
	});
});

describe('a recall step while the answer streams', () => {
	it('reaches the step list with its memories', async () => {
		const memories = [{ id: 'm1', content: 'Is vegetarian.', category: 'fact', score: 0.7 }];
		const seen: CoreToolStepUpdate[] = [];
		const turn = awaitCoreTurn({
			sessionId: 'c-r',
			signal: new AbortController().signal,
			startTurn: async () => 't-r',
			cancelTurn: async () => true,
			onDelta: () => {},
			onToolStep: (step) => seen.push(step)
		});
		await Promise.resolve();
		const ids = { session_id: 'c-r', turn_id: 't-r' };
		__emitCoreEventForTest({
			type: 'toolStep',
			...ids,
			step_id: 'memory-recall-t-r',
			tool_name: 'memory_recall',
			status: 'done',
			label: '1 memory recalled',
			args: { memories }
		} as never);
		__emitCoreEventForTest({ type: 'turnComplete', ...ids, stop_reason: null } as never);
		await turn;

		const { applyCoreToolStep } = await import('#lib/stores/chat/coreDriver.ts');
		const [step] = applyCoreToolStep([], seen[0]);
		expect(step.toolName).toBe('memory_recall');
		expect(step.status).toBe('done');
		expect(step.args).toEqual({ memories });
	});
});

describe('runLiveCoreChatTurn', () => {
	it('shows only the model call in flight, its reasoning in think tags', async () => {
		mocks.chat_send_turn.mockResolvedValueOnce({ conversationId: 'c9', turnId: 't9' });
		mocks.db_get_conversation.mockResolvedValue({
			id: 'c9',
			messages: [{ role: 'assistant', content: 'Answer.' }]
		});
		const shown: string[] = [];
		const turn = runLiveCoreChatTurn({
			conversationId: 'c9',
			content: 'q',
			workdir: null,
			thinkingEnabled: true,
			reasoningEffort: null,
			customInstructions: null,
			signal: new AbortController().signal,
			onDelta: (text) => shown.push(text),
			onContextNotice: () => {}
		});
		await vi.waitFor(() => expect(mocks.chat_send_turn).toHaveBeenCalled());
		await Promise.resolve();
		const ids = { session_id: 'c9', turn_id: 't9' };
		const emit = (event: Record<string, unknown>) =>
			__emitCoreEventForTest({ ...ids, ...event } as never);
		emit({ type: 'toolRoundStart', round: 1 });
		emit({ type: 'reasoningDelta', delta: 'plan one' });
		emit({ type: 'tokenDelta', delta: 'Searching.', provisional: false });
		emit({ type: 'toolRoundStart', round: 2 });
		emit({ type: 'reasoningDelta', delta: 'plan two' });
		const second = shown.at(-1) ?? '';
		emit({ type: 'tokenDelta', delta: 'Answer.', provisional: false });
		emit({ type: 'turnComplete', stop_reason: null });

		expect(await turn).toBe('Answer.');
		expect(shown).toContain('');
		expect(second).toContain('<think>');
		expect(second).toContain('plan two');
		expect(second).not.toContain('plan one');
		expect(shown.at(-1)).not.toContain('Searching.');
	});

	it('says that the reply is read aloud only when it is', async () => {
		mocks.db_get_conversation.mockResolvedValue({
			id: 'c10',
			messages: [{ role: 'assistant', content: 'ok' }]
		});
		const sent = async (turnId: string, spoken?: boolean) => {
			mocks.chat_send_turn.mockResolvedValueOnce({ conversationId: 'c10', turnId });
			const turn = runLiveCoreChatTurn({
				conversationId: 'c10',
				content: 'q',
				workdir: null,
				thinkingEnabled: null,
				reasoningEffort: null,
				customInstructions: null,
				spoken,
				signal: new AbortController().signal,
				onDelta: () => {},
				onContextNotice: () => {}
			});
			await vi.waitFor(() => expect(mocks.chat_send_turn).toHaveBeenCalled());
			await Promise.resolve();
			__emitCoreEventForTest({
				type: 'turnComplete',
				session_id: 'c10',
				turn_id: turnId,
				stop_reason: null
			} as never);
			await turn;
			const { req } = mocks.chat_send_turn.mock.lastCall![0] as { req: object };
			mocks.chat_send_turn.mockClear();
			return req;
		};
		expect(await sent('t1', true)).toMatchObject({ spoken: true });
		expect(await sent('t2', false)).not.toHaveProperty('spoken');
		expect(await sent('t3')).not.toHaveProperty('spoken');
	});
});

describe('what core saved in the chat', () => {
	const summary = { role: 'system', content: '[Earlier conversation summary]\nIt began.' };
	const chat = () => ({
		messages: ['q1', 'a1', 'q2', 'a2'].map((content, i) => ({
			role: i % 2 ? ('assistant' as const) : ('user' as const),
			content
		})) as ChatMessage[],
		messageSteps: { 1: [], 3: [{ id: 's' }] } as never,
		messageStats: {},
		messageStops: { 3: 'length' as const }
	});

	it('has its summary go in at its place, and each message keeps its steps and stop', () => {
		const c = chat();
		const saved = [...c.messages.slice(0, 2), summary, ...c.messages.slice(2)] as never;
		adoptSaved(c, saved);
		expect(c.messages.map((m) => m.content)).toEqual(['q1', 'a1', summary.content, 'q2', 'a2']);
		expect(c.messageSteps).toEqual({ 1: [], 4: [{ id: 's' }] });
		expect(c.messageStops).toEqual({ 4: 'length' });
		adoptSaved(c, saved);
		expect(c.messages).toHaveLength(5);
	});

	it('comes with the messages the turn took in, which go at the end', () => {
		const c = chat();
		c.messages = c.messages.slice(0, 3);
		c.messageSteps = {} as never;
		c.messageStops = {} as never;
		const image = { type: 'image_url', image_url: { url: 'data:image/png;base64,AA' } };
		const parts = [{ type: 'text', text: 'like this' }, image];
		const saved = [
			...c.messages.slice(0, 2),
			summary,
			c.messages[2],
			{ role: 'user', content: 'skip the prices' },
			{ role: 'user', content: `\u0000MM\u0000${JSON.stringify(parts)}` },
			{ role: 'assistant', content: 'a2' }
		] as never;
		const all = ['q1', 'a1', summary.content, 'q2', 'skip the prices', parts];
		// The answer is the caller's to add, with its steps and stats.
		adoptSaved(c, saved);
		expect(c.messages.map((m) => m.content)).toEqual(all);
		adoptSaved(c, saved);
		expect(c.messages).toHaveLength(all.length);
	});

	it('reaches the window when the turn was stopped too', async () => {
		mocks.chat_send_turn.mockResolvedValueOnce({ conversationId: 'c11', turnId: 't11' });
		mocks.db_get_conversation.mockResolvedValue({ id: 'c11', messages: [summary] });
		const onSaved = vi.fn();
		const turn = runLiveCoreChatTurn({
			conversationId: 'c11',
			content: 'q',
			workdir: null,
			thinkingEnabled: null,
			reasoningEffort: null,
			customInstructions: null,
			signal: new AbortController().signal,
			onDelta: () => {},
			onContextNotice: () => {},
			onSaved
		});
		await vi.waitFor(() => expect(mocks.chat_send_turn).toHaveBeenCalled());
		__emitCoreEventForTest({
			type: 'turnError',
			session_id: 'c11',
			turn_id: 't11',
			message: 'Turn cancelled',
			cancelled: true
		});
		await expect(turn).rejects.toThrow('Turn cancelled');
		expect(onSaved).toHaveBeenCalledWith([summary]);
	});
});

describe('steering a core turn', () => {
	it('says how many steering messages the turn took', async () => {
		const taken: number[] = [];
		const turn = awaitCoreTurn({
			sessionId: 'st-1',
			signal: new AbortController().signal,
			startTurn: async () => 't1',
			cancelTurn: async () => true,
			onDelta: () => {},
			onSteeringTaken: (count) => taken.push(count)
		});
		await Promise.resolve();
		__emitCoreEventForTest({
			type: 'steeringTaken',
			session_id: 'st-1',
			turn_id: 't1',
			count: 2
		} as never);
		__emitCoreEventForTest({
			type: 'steeringTaken',
			session_id: 'other',
			turn_id: 't9',
			count: 5
		} as never);
		__emitCoreEventForTest({
			type: 'turnComplete',
			session_id: 'st-1',
			turn_id: 't1',
			stop_reason: null
		} as never);
		await turn;
		expect(taken).toEqual([2]);
	});
});

describe('how a core turn ended', () => {
	it('hands the stop reason over when the turn completes', async () => {
		let reason: string | null | undefined;
		const turn = awaitCoreTurn({
			sessionId: 'sh-7',
			signal: new AbortController().signal,
			startTurn: async () => 't7',
			cancelTurn: async () => true,
			onDelta: () => {},
			onComplete: (r) => (reason = r)
		});
		await Promise.resolve();
		__emitCoreEventForTest({
			type: 'turnComplete',
			session_id: 'sh-7',
			turn_id: 't7',
			stop_reason: 'max_iterations'
		} as never);
		await turn;
		expect(reason).toBe('max_iterations');
	});

	/**
	 * The event bus drops events when a window falls behind. A turn whose end
	 * was among them used to leave its chat waiting forever.
	 */
	it('gives up on a turn that ended while events were dropped', async () => {
		const isRunning = vi.fn().mockResolvedValue(false);
		const turn = awaitCoreTurn({
			sessionId: 'c-lost',
			signal: new AbortController().signal,
			startTurn: async () => 't-lost',
			cancelTurn: async () => true,
			isRunning,
			onDelta: () => {}
		});
		await Promise.resolve();
		__emitCoreEventForTest({ type: 'resyncRequired', last_seq: 5 });
		await expect(turn).rejects.toBeInstanceOf(CoreTurnLostError);
		expect(isRunning).toHaveBeenCalledWith('t-lost');
	});

	it('keeps waiting for a turn that is still running after a resync', async () => {
		const turn = awaitCoreTurn({
			sessionId: 'c-on',
			signal: new AbortController().signal,
			startTurn: async () => 't-on',
			cancelTurn: async () => true,
			isRunning: async () => true,
			onDelta: () => {}
		});
		await Promise.resolve();
		__emitCoreEventForTest({ type: 'resyncRequired', last_seq: 5 });
		await Promise.resolve();
		__emitCoreEventForTest({
			type: 'turnComplete',
			session_id: 'c-on',
			turn_id: 't-on',
			stop_reason: null
		} as never);
		await expect(turn).resolves.toBe('');
	});

	it('asks about a resync that came before core acknowledged the turn', async () => {
		let ack: (id: string) => void = () => {};
		const isRunning = vi.fn().mockResolvedValue(false);
		const turn = awaitCoreTurn({
			sessionId: 'c-early',
			signal: new AbortController().signal,
			startTurn: () => new Promise<string>((r) => (ack = r)),
			cancelTurn: async () => true,
			isRunning,
			onDelta: () => {}
		});
		__emitCoreEventForTest({ type: 'resyncRequired', last_seq: 5 });
		expect(isRunning).not.toHaveBeenCalled();
		ack('t-early');
		await expect(turn).rejects.toBeInstanceOf(CoreTurnLostError);
		expect(isRunning).toHaveBeenCalledWith('t-early');
	});

	/**
	 * Stop on a turn core no longer runs (its end was never sent) used to wait
	 * for that end forever, and the Shell tab kept its prompt.
	 */
	it('ends the wait when Stop finds no turn left in core', async () => {
		const abort = new AbortController();
		const cancelTurn = vi.fn().mockResolvedValue(false);
		const turn = awaitCoreTurn({
			sessionId: 'c-gone',
			signal: abort.signal,
			startTurn: async () => 't-gone',
			cancelTurn,
			onDelta: () => {}
		});
		await Promise.resolve();
		abort.abort();
		await expect(turn).rejects.toThrow('Aborted');
		expect(cancelTurn).toHaveBeenCalledTimes(1);
	});

	it('waits for core to end a turn that Stop cancelled', async () => {
		const abort = new AbortController();
		const turn = awaitCoreTurn({
			sessionId: 'c-stop',
			signal: abort.signal,
			startTurn: async () => 't-stop',
			cancelTurn: async () => true,
			onDelta: () => {}
		});
		await Promise.resolve();
		abort.abort();
		await Promise.resolve();
		__emitCoreEventForTest({
			type: 'turnError',
			session_id: 'c-stop',
			turn_id: 't-stop',
			message: 'Turn cancelled',
			cancelled: true
		} as never);
		await expect(turn).rejects.toThrow('Turn cancelled');
	});

	it('cancels again once core acknowledges a turn stopped before its ack', async () => {
		let ack: (id: string) => void = () => {};
		const abort = new AbortController();
		const cancelTurn = vi.fn().mockResolvedValue(false);
		const turn = awaitCoreTurn({
			sessionId: 'c-race',
			signal: abort.signal,
			startTurn: () => new Promise<string>((r) => (ack = r)),
			cancelTurn,
			onDelta: () => {}
		});
		abort.abort();
		await Promise.resolve();
		ack('t-race');
		await expect(turn).rejects.toThrow('Aborted');
		expect(cancelTurn).toHaveBeenCalledTimes(2);
	});

	it('reads a lost chat turn’s answer back from what core saved', async () => {
		mocks.chat_send_turn.mockResolvedValueOnce({ conversationId: 'c8', turnId: 't8' });
		mocks.chat_turn_running.mockResolvedValue(false);
		mocks.db_get_conversation.mockResolvedValue({
			id: 'c8',
			messages: [
				{ role: 'user', content: 'q' },
				{ role: 'assistant', content: 'Saved answer.' }
			]
		});
		const turn = runLiveCoreChatTurn({
			conversationId: 'c8',
			content: 'q',
			workdir: null,
			thinkingEnabled: null,
			reasoningEffort: null,
			customInstructions: null,
			signal: new AbortController().signal,
			onDelta: () => {},
			onContextNotice: () => {}
		});
		await vi.waitFor(() => expect(mocks.chat_send_turn).toHaveBeenCalled());
		await Promise.resolve();
		__emitCoreEventForTest({ type: 'resyncRequired', last_seq: 5 });
		expect(await turn).toBe('Saved answer.');
	});

	it('fails a lost chat turn that saved no answer', async () => {
		mocks.chat_send_turn.mockResolvedValueOnce({ conversationId: 'c10', turnId: 't10' });
		mocks.chat_turn_running.mockResolvedValue(false);
		mocks.db_get_conversation.mockResolvedValue({
			id: 'c10',
			messages: [{ role: 'user', content: 'q' }]
		});
		const turn = runLiveCoreChatTurn({
			conversationId: 'c10',
			content: 'q',
			workdir: null,
			thinkingEnabled: null,
			reasoningEffort: null,
			customInstructions: null,
			signal: new AbortController().signal,
			onDelta: () => {},
			onContextNotice: () => {}
		});
		await vi.waitFor(() => expect(mocks.chat_send_turn).toHaveBeenCalled());
		await Promise.resolve();
		__emitCoreEventForTest({ type: 'resyncRequired', last_seq: 5 });
		await expect(turn).rejects.toThrow('without a saved answer');
	});

	it('reads core’s reasons as the stop marker does', () => {
		expect(agentStopReason('max_iterations')).toBe('max_iterations');
		expect(agentStopReason('stuck: repeated run_command 3 times')).toBe('forced_stop');
		expect(agentStopReason('tool_call_rejected: bad JSON')).toBe('forced_stop');
		expect(agentStopReason('length')).toBe('length');
		expect(agentStopReason(null)).toBeNull();
		expect(agentStopReason('something else')).toBeNull();
	});
});
