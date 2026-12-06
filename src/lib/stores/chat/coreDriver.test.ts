import { beforeEach, describe, expect, it, vi } from 'vitest';

const mocks = vi.hoisted(() => ({
	chat_send_turn: vi.fn(),
	chat_steer_turn: vi.fn(),
	chat_cancel_turn: vi.fn(),
	chat_compact: vi.fn(),
	notebook_chat_send: vi.fn(),
	db_get_conversation: vi.fn()
}));

vi.mock('#lib/ipc/rpc.ts', () => ({
	rpc: {
		chat_send_turn: mocks.chat_send_turn,
		chat_steer_turn: mocks.chat_steer_turn,
		chat_cancel_turn: mocks.chat_cancel_turn,
		chat_compact: mocks.chat_compact,
		notebook_chat_send: mocks.notebook_chat_send,
		db_get_conversation: mocks.db_get_conversation
	}
}));

import {
	agentStopReason,
	awaitCoreTurn,
	CoreChatDriver,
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

	it('reads core’s reasons as the stop marker does', () => {
		expect(agentStopReason('max_iterations')).toBe('max_iterations');
		expect(agentStopReason('stuck: repeated run_command 3 times')).toBe('forced_stop');
		expect(agentStopReason('tool_call_rejected: bad JSON')).toBe('forced_stop');
		expect(agentStopReason(null)).toBeNull();
		expect(agentStopReason('something else')).toBeNull();
	});
});
