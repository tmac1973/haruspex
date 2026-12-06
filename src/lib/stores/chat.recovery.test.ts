import { describe, it, expect, vi, beforeEach } from 'vitest';

// Loaded once while the file is collected, where no timeout applies. The
// store pulls in a large module graph whose first load takes seconds; left to
// the first test's `await import`, it counts against that test's 5 s timeout,
// which a busy machine overruns (#409). Later imports after resetModules
// re-run the cached modules and take milliseconds.
import '#lib/stores/chat.svelte.ts';

// Error-recovery behavior of the chat store: retryLastTurn, the
// queue-and-auto-send-while-starting path, and the send gate for a
// stopped/errored backend. Mock setup mirrors chat.test.ts.

// The turn runs in haruspex-core; each test scripts what core does.
vi.mock('#lib/stores/chat/coreDriver.ts', async (importOriginal) =>
	(await import('#lib/testing/coreChat.ts')).mockCoreChatDriver(importOriginal)
);

vi.mock('#lib/api.ts', async (importOriginal) => {
	// The pure helpers and error classes are the real ones; a copy here could
	// drift. The network calls are left out: nothing here should reach them.
	const {
		unansweredNotice,
		withNotice,
		mergeLeadingSystemMessages,
		ApiError,
		ResponseCutOffError,
		messageText
	} = await importOriginal<typeof import('#lib/api.ts')>();
	return {
		unansweredNotice,
		withNotice,
		mergeLeadingSystemMessages,
		ApiError,
		ResponseCutOffError,
		messageText
	};
});

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore({}, () => {
		throw new Error('not available');
	})
);

describe('chat store error recovery', () => {
	beforeEach(() => {
		vi.resetModules();
		// The vi.mock factory result is cached across resetModules, so the
		// runLiveCoreChatTurn spy keeps its call log between tests unless cleared.
		vi.clearAllMocks();
	});

	async function importChat() {
		return await import('#lib/stores/chat.svelte.ts');
	}

	/** The live $state proxy — mutating it drives the store's watcher. */
	async function serverState() {
		return (await import('#lib/stores/llamaServer.svelte.ts')).getServerState();
	}

	/** Force the module-scope $effect watcher to run against fresh state. */
	async function flushEffects(): Promise<void> {
		const { flushSync } = await import('svelte');
		flushSync();
		// Let the dispatched turn's promise chain settle too.
		for (let i = 0; i < 30; i++) await Promise.resolve();
	}

	async function mockAnswer(text: string) {
		const { runLiveCoreChatTurn } = await import('#lib/stores/chat/coreDriver.ts');
		const { answers } = await import('#lib/testing/coreChat.ts');
		vi.mocked(runLiveCoreChatTurn).mockImplementation(answers(text));
		return runLiveCoreChatTurn;
	}

	it('retryLastTurn re-runs the failed turn without duplicating the user message', async () => {
		const { runLiveCoreChatTurn } = await import('#lib/stores/chat/coreDriver.ts');
		vi.mocked(runLiveCoreChatTurn)
			.mockRejectedValueOnce(new Error('boom'))
			.mockImplementationOnce(async (options) => {
				options.onDelta('Recovered!');
				return 'Recovered!';
			});

		const chat = await importChat();
		(await serverState()).status = 'ready';

		await chat.sendMessage('Hello');
		expect(chat.getErrorMessage()).toBe('boom');
		expect(chat.getLastTurnFailed()).toBe(true);
		const conv = chat.getActiveConversation()!;
		expect(conv.messages.filter((m) => m.role === 'user')).toHaveLength(1);

		await chat.retryLastTurn();

		expect(chat.getErrorMessage()).toBeNull();
		expect(chat.getLastTurnFailed()).toBe(false);
		expect(conv.messages.filter((m) => m.role === 'user')).toHaveLength(1);
		const last = conv.messages[conv.messages.length - 1];
		expect(last.role).toBe('assistant');
		expect(last.content).toBe('Recovered!');
		expect(runLiveCoreChatTurn).toHaveBeenCalledTimes(2);
	});

	/** Core saves nothing for an empty answer; the chat used to just stop. */
	it('shows an error with Retry when core answers with nothing', async () => {
		await mockAnswer('');
		const chat = await importChat();
		(await serverState()).status = 'ready';

		await chat.sendMessage('Hello');

		expect(chat.getErrorMessage()).toBe('The model ended its turn without an answer.');
		expect(chat.getLastTurnFailed()).toBe(true);
		expect(chat.getActiveConversation()!.messages.at(-1)?.role).toBe('user');
	});

	it('queues a send while the server is starting and dispatches exactly once on ready', async () => {
		const runLiveCoreChatTurn = await mockAnswer('Hi!');
		const chat = await importChat();
		const server = await serverState();
		server.status = 'starting';

		const accepted = await chat.sendMessage('Hello');
		expect(accepted).toBe(true);
		expect(chat.getQueuedForStartup()).toBe(true);
		expect(runLiveCoreChatTurn).not.toHaveBeenCalled();
		const conv = chat.getActiveConversation()!;
		// The user message is already visible in history while queued.
		expect(conv.messages).toHaveLength(1);
		expect(conv.messages[0].role).toBe('user');

		server.status = 'ready';
		await flushEffects();

		expect(runLiveCoreChatTurn).toHaveBeenCalledTimes(1);
		expect(chat.getQueuedForStartup()).toBe(false);
		expect(conv.messages).toHaveLength(2);
		expect(conv.messages[1].content).toBe('Hi!');

		// Later status churn must not re-dispatch the consumed queue slot.
		server.status = 'starting';
		await flushEffects();
		server.status = 'ready';
		await flushEffects();
		expect(runLiveCoreChatTurn).toHaveBeenCalledTimes(1);
	});

	it('starting → error converts the queued send into the error banner with retry', async () => {
		const chat = await importChat();
		const server = await serverState();
		server.status = 'starting';

		await chat.sendMessage('Hello');
		expect(chat.getQueuedForStartup()).toBe(true);

		server.status = 'error';
		server.errorMessage = 'model exploded';
		await flushEffects();

		expect(chat.getQueuedForStartup()).toBe(false);
		expect(chat.getErrorMessage()).toBe('The model failed to start: model exploded');
		expect(chat.getLastTurnFailed()).toBe(true);
		const { runLiveCoreChatTurn } = await import('#lib/stores/chat/coreDriver.ts');
		expect(runLiveCoreChatTurn).not.toHaveBeenCalled();
		// The user message stays in history for Retry.
		expect(chat.getActiveConversation()!.messages).toHaveLength(1);
	});

	it('cancelGeneration while queued unqueues the send and keeps the message in history', async () => {
		const chat = await importChat();
		const server = await serverState();
		server.status = 'starting';

		await chat.sendMessage('Hello');
		expect(chat.getQueuedForStartup()).toBe(true);

		chat.cancelGeneration();

		expect(chat.getQueuedForStartup()).toBe(false);
		expect(chat.getErrorMessage()).toBe('Cancelled before the model started.');
		expect(chat.getLastTurnFailed()).toBe(true);
		expect(chat.getActiveConversation()!.messages).toHaveLength(1);

		// The server coming ready later must NOT fire the cancelled send.
		server.status = 'ready';
		await flushEffects();
		const { runLiveCoreChatTurn } = await import('#lib/stores/chat/coreDriver.ts');
		expect(runLiveCoreChatTurn).not.toHaveBeenCalled();
	});

	it('rejects a send while the server is stopped, leaving the input unconsumed', async () => {
		const chat = await importChat();
		// server store default status is 'stopped'

		const accepted = await chat.sendMessage('Hello');

		expect(accepted).toBe(false);
		expect(chat.getConversations()).toHaveLength(0);
		const { getToasts } = await import('#lib/stores/toasts.svelte.ts');
		expect(getToasts().some((t) => t.kind === 'error' && t.message.includes("isn't running"))).toBe(
			true
		);
	});
});
