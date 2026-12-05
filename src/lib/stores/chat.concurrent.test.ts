import { describe, it, expect, vi, beforeEach, beforeAll } from 'vitest';
import type { CoreChatTurnArgs } from '#lib/testing/coreChat.ts';
import type { CheckpointEvent } from '#lib/agent/loop.ts';

// Conversations running turns side by side: each has its own run state
// (streaming text, Stop, error banner), and one conversation's turn never
// blocks another's send. Mock setup mirrors chat.recovery.test.ts.

// The turn runs in haruspex-core; each test scripts what core does.
vi.mock('#lib/stores/chat/coreDriver.ts', async (importOriginal) =>
	(await import('#lib/testing/coreChat.ts')).mockCoreChatDriver(importOriginal)
);

/** What core is told to steer a running turn with, and whether it took it. */
const steer = vi.hoisted(() => ({ calls: [] as unknown[], takes: true }));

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
	(await import('#lib/testing/invoke.ts')).mockTauriCore(
		{
			chat_steer_turn: (args) => {
				steer.calls.push(args);
				return steer.takes;
			}
		},
		() => {
			throw new Error('not available');
		}
	)
);

// The task notices and store, reduced to what the chat store uses: the test
// queues a notice and calls the handler the store registered.
const tasks = vi.hoisted(() => ({
	handler: null as ((owner: string) => void) | null,
	pending: new Map<string, string>()
}));
vi.mock('#lib/tasks/notices.ts', () => ({
	setChatTaskHandler: (fn: (owner: string) => void) => {
		tasks.handler = fn;
		return () => {};
	},
	takeNotices: async (owner: string) => {
		const text = tasks.pending.get(owner) ?? '';
		tasks.pending.delete(owner);
		return { text, images: [] };
	}
}));
vi.mock('#lib/tasks/store.svelte.ts', () => ({
	hasPendingNotices: (owner: string) => tasks.pending.has(owner),
	initTasks: async () => {},
	ownersWithNotices: () => [],
	getTasks: () => []
}));

const toasts = vi.hoisted(() => ({ showToast: vi.fn() }));
vi.mock('#lib/stores/toasts.svelte.ts', () => toasts);

describe('concurrent chat conversations', () => {
	// The first import of the chat store transforms its whole module graph:
	// ~0.4 s here, and past the 5 s test timeout on a loaded CI runner. Every
	// test re-imports it after `vi.resetModules()`, but that only re-evaluates
	// from Vite's transform cache (~20 ms). Pay the cold import once, here,
	// so it never counts against whichever test the shuffle puts first. The
	// work is bounded (one module graph), so a hook timeout covers it.
	beforeAll(async () => {
		await import('#lib/stores/chat.svelte.ts');
		await import('#lib/stores/llamaServer.svelte.ts');
	}, 60_000);

	beforeEach(() => {
		vi.resetModules();
		vi.clearAllMocks();
		steer.calls = [];
		steer.takes = true;
	});

	async function setup() {
		const chat = await import('#lib/stores/chat.svelte.ts');
		const { getServerState } = await import('#lib/stores/llamaServer.svelte.ts');
		getServerState().status = 'ready';
		return chat;
	}

	async function settle(): Promise<void> {
		for (let i = 0; i < 30; i++) await Promise.resolve();
	}

	/**
	 * Core streams `answer in <id>` and then waits until the test lets it
	 * finish (or the turn is stopped), so turns can overlap.
	 */
	async function heldTurns() {
		const { runLiveCoreChatTurn } = await import('#lib/stores/chat/coreDriver.ts');
		const finish = new Map<string, () => void>();
		vi.mocked(runLiveCoreChatTurn).mockImplementation(
			(options: CoreChatTurnArgs) =>
				new Promise<string>((resolve, reject) => {
					const id = options.conversationId;
					const text = `answer in ${id}`;
					options.onDelta(text);
					options.signal.addEventListener('abort', () =>
						reject(new DOMException('aborted', 'AbortError'))
					);
					finish.set(id, () => resolve(text));
				})
		);
		return { finish, runLiveCoreChatTurn };
	}

	it('runs a turn in a second conversation while the first is still running', async () => {
		const { finish } = await heldTurns();
		const chat = await setup();

		const a = chat.createConversation();
		const sentA = chat.sendMessage('first');
		await settle();
		const b = chat.createConversation();
		const sentB = chat.sendMessage('second');
		await settle();

		expect(chat.getRun(a).generating).toBe(true);
		expect(chat.getRun(b).generating).toBe(true);
		expect(chat.getRun(a).streamingContent).toBe(`answer in ${a}`);
		expect(chat.getRun(b).streamingContent).toBe(`answer in ${b}`);
		// The getters report the open conversation.
		expect(chat.getStreamingContent()).toBe(`answer in ${b}`);

		finish.get(a)!();
		await sentA;
		expect(chat.getRun(a).generating).toBe(false);
		expect(chat.getRun(b).generating).toBe(true);

		finish.get(b)!();
		await sentB;
		const conv = (id: string) => chat.getConversations().find((c) => c.id === id)!;
		expect(conv(a).messages.map((m) => m.content)).toEqual(['first', `answer in ${a}`]);
		expect(conv(b).messages.map((m) => m.content)).toEqual(['second', `answer in ${b}`]);
	});

	it('steers a busy conversation with a second send, through core', async () => {
		const { finish, runLiveCoreChatTurn } = await heldTurns();
		const chat = await setup();

		const a = chat.createConversation();
		const sent = chat.sendMessage('first');
		await settle();
		expect(await chat.sendMessage('also this')).toBe(true);
		await settle();
		expect(steer.calls).toEqual([{ conversationId: a, message: 'also this', images: null }]);
		// No second turn: the running one takes it.
		expect(runLiveCoreChatTurn).toHaveBeenCalledTimes(1);

		finish.get(a)!();
		await sent;
		expect(chat.getRun(a).takeReturned()).toEqual({ text: [], images: [] });
	});

	it('hands steering back to the input box when the turn ended before core took it', async () => {
		await heldTurns();
		const chat = await setup();
		steer.takes = false;

		const a = chat.createConversation();
		const sent = chat.sendMessage('first');
		await settle();
		await chat.sendMessage('never mind');
		await settle();
		chat.cancelGeneration(a);
		await sent;

		const conv = chat.getConversations().find((c) => c.id === a)!;
		expect(conv.messages.map((m) => m.content)).not.toContain('never mind');
		expect(chat.getRun(a).takeReturned()).toEqual({ text: ['never mind'], images: [] });
	});

	it('marks a conversation unread when its turn ends elsewhere, until it is opened', async () => {
		const { finish } = await heldTurns();
		const chat = await setup();

		const a = chat.createConversation();
		const sent = chat.sendMessage('first');
		await settle();
		chat.createConversation();

		finish.get(a)!();
		await sent;
		const conv = () => chat.getConversations().find((c) => c.id === a)!;
		expect(conv().unread).toBe(true);

		await chat.setActiveConversation(a);
		expect(conv().unread).toBe(false);
	});

	/** A video task ended for `id`. */
	function taskEnded(id: string, notice: string): void {
		tasks.pending.set(`chat:${id}`, notice);
		tasks.handler!(`chat:${id}`);
	}

	it('runs a notice turn in an idle conversation that is not open, and says so', async () => {
		const { finish } = await heldTurns();
		const chat = await setup();
		await chat.initChatStore();

		const a = chat.createConversation();
		const b = chat.createConversation();
		taskEnded(a, 'Video render finished: /tmp/a.mp4.');
		await settle();

		expect(chat.getActiveConversationId()).toBe(b);
		expect(chat.getRun(a).generating).toBe(true);
		expect(toasts.showToast).toHaveBeenCalledWith(
			chat.noticeToast('New chat'),
			expect.objectContaining({ actionLabel: 'Open' })
		);

		finish.get(a)!();
		await settle();
		const conv = chat.getConversations().find((c) => c.id === a)!;
		expect(conv.messages[0].content).toBe('Video render finished: /tmp/a.mp4.');
		expect(conv.unread).toBe(true);
	});

	it('holds a notice for a busy conversation until its turn ends', async () => {
		const { finish, runLiveCoreChatTurn } = await heldTurns();
		const chat = await setup();
		await chat.initChatStore();

		const a = chat.createConversation();
		const sent = chat.sendMessage('first');
		await settle();
		taskEnded(a, 'Video render finished: /tmp/a.mp4.');
		await settle();
		expect(runLiveCoreChatTurn).toHaveBeenCalledTimes(1);

		finish.get(a)!();
		await sent;
		await new Promise((r) => setTimeout(r, 0));
		await settle();
		expect(runLiveCoreChatTurn).toHaveBeenCalledTimes(2);
		const conv = chat.getConversations().find((c) => c.id === a)!;
		expect(conv.messages.map((m) => m.content).slice(0, 3)).toEqual([
			'first',
			`answer in ${a}`,
			'Video render finished: /tmp/a.mp4.'
		]);
	});

	it('holds notices after the user stops a turn', async () => {
		const { runLiveCoreChatTurn } = await heldTurns();
		const chat = await setup();
		await chat.initChatStore();

		const a = chat.createConversation();
		const sent = chat.sendMessage('first');
		await settle();
		chat.cancelGeneration(a);
		await sent;
		taskEnded(a, 'Video render finished: /tmp/a.mp4.');
		await new Promise((r) => setTimeout(r, 0));
		await settle();
		expect(runLiveCoreChatTurn).toHaveBeenCalledTimes(1);
		expect(chat.getRun(a).busy).toBe(false);
	});

	it('marks an answer core stopped at the turn limit, and holds notices until Continue', async () => {
		const { runLiveCoreChatTurn } = await import('#lib/stores/chat/coreDriver.ts');
		vi.mocked(runLiveCoreChatTurn).mockImplementation(async (options: CoreChatTurnArgs) => {
			const text = `answer in ${options.conversationId}`;
			options.onDelta(text);
			options.onComplete?.('max_iterations');
			return text;
		});
		const chat = await setup();
		await chat.initChatStore();

		const a = chat.createConversation();
		await chat.sendMessage('first');
		const conv = () => chat.getConversations().find((c) => c.id === a)!;
		expect(conv().messageStops[1]).toBe('max_iterations');

		taskEnded(a, 'Video render finished: /tmp/a.mp4.');
		await new Promise((r) => setTimeout(r, 0));
		await settle();
		expect(runLiveCoreChatTurn).toHaveBeenCalledTimes(1);

		// Continue runs a turn of its own; the notice follows it.
		vi.mocked(runLiveCoreChatTurn).mockImplementation(async (options: CoreChatTurnArgs) => {
			options.onDelta('done');
			options.onComplete?.(null);
			return 'done';
		});
		await chat.continueTurn(a);
		await new Promise((r) => setTimeout(r, 0));
		await settle();
		expect(runLiveCoreChatTurn).toHaveBeenCalledTimes(3);
		expect(conv().messageStops[3]).toBeUndefined();
		expect(conv().messages.map((m) => m.content)).toContain('Video render finished: /tmp/a.mp4.');
	});

	it('marks an answer core stopped early as such', async () => {
		const { runLiveCoreChatTurn } = await import('#lib/stores/chat/coreDriver.ts');
		vi.mocked(runLiveCoreChatTurn).mockImplementation(async (options: CoreChatTurnArgs) => {
			options.onDelta('partial');
			options.onComplete?.('stuck: repeated web_search 3 times');
			return 'partial';
		});
		const chat = await setup();
		const a = chat.createConversation();
		await chat.sendMessage('first');
		expect(chat.getConversations().find((c) => c.id === a)!.messageStops[1]).toBe('forced_stop');
	});

	it('does not mark unread a conversation shown on the Remote control page', async () => {
		const { finish } = await heldTurns();
		const chat = await setup();

		const a = chat.createConversation();
		const sent = chat.sendMessage('first');
		await settle();
		chat.createConversation();
		chat.noteViewedOnWeb(a);

		finish.get(a)!();
		await sent;
		expect(chat.getConversations().find((c) => c.id === a)!.unread).toBe(false);
	});

	it('does not mark the open conversation unread', async () => {
		const { finish } = await heldTurns();
		const chat = await setup();

		const a = chat.createConversation();
		const sent = chat.sendMessage('first');
		await settle();
		finish.get(a)!();
		await sent;

		expect(chat.getConversations().find((c) => c.id === a)!.unread).toBe(false);
	});

	it('stopping one conversation leaves the other running', async () => {
		const { finish } = await heldTurns();
		const chat = await setup();

		const a = chat.createConversation();
		const sentA = chat.sendMessage('first');
		await settle();
		const b = chat.createConversation();
		const sentB = chat.sendMessage('second');
		await settle();

		chat.cancelGeneration(b);
		await sentB;
		expect(chat.getRun(b).generating).toBe(false);
		expect(chat.getRun(a).generating).toBe(true);

		finish.get(a)!();
		await sentA;
	});

	it("shows a failed turn's error only in its own conversation", async () => {
		const { runLiveCoreChatTurn } = await import('#lib/stores/chat/coreDriver.ts');
		vi.mocked(runLiveCoreChatTurn).mockRejectedValueOnce(new Error('boom'));
		const chat = await setup();

		const a = chat.createConversation();
		await chat.sendMessage('first');
		expect(chat.getErrorMessage()).toBe('boom');

		const b = chat.createConversation();
		expect(chat.getActiveConversationId()).toBe(b);
		expect(chat.getErrorMessage()).toBeNull();

		await chat.setActiveConversation(a);
		expect(chat.getErrorMessage()).toBe('boom');
		expect(chat.getLastTurnFailed()).toBe(true);
	});

	it('deleting a busy conversation stops its turn', async () => {
		await heldTurns();
		const chat = await setup();

		const a = chat.createConversation();
		const sent = chat.sendMessage('first');
		await settle();
		const run = chat.getRun(a);
		expect(run.generating).toBe(true);

		await chat.deleteConversation(a);
		await sent;
		expect(run.generating).toBe(false);
		expect(chat.getRun(a).generating).toBe(false);
	});

	/** A turn that stops at core's checkpoint, then answers `text`. */
	async function checkpointTurn(event: CheckpointEvent, text: string, seen: { decision: unknown }) {
		const { runLiveCoreChatTurn } = await import('#lib/stores/chat/coreDriver.ts');
		const { promptSessionCheckpoint } = await import('#lib/agent/loop/checkpointGate.ts');
		vi.mocked(runLiveCoreChatTurn).mockImplementationOnce(async (opts: CoreChatTurnArgs) => {
			seen.decision = await promptSessionCheckpoint(opts.conversationId, event, opts.signal);
			if (opts.signal.aborted) throw new DOMException('aborted', 'AbortError');
			if (text) opts.onDelta(text);
			return text;
		});
	}

	it('resolves an active checkpoint via sendMessage steering, ignores empty input, and wraps up cleanly', async () => {
		const seen = { decision: null as unknown };
		await checkpointTurn(
			{ kind: 'step_limit', stepsTaken: 15, stepBudget: 15, stepIncrement: 15 },
			'steered answer',
			seen
		);

		const chat = await setup();
		const id = chat.createConversation();
		const turn = chat.sendMessage('research topic');
		await vi.waitFor(() => expect(chat.getRun(id).checkpoint?.kind).toBe('step_limit'));

		// Empty input is rejected and does not resolve the checkpoint.
		expect(await chat.sendMessage('   ')).toBe(false);
		expect(chat.getRun(id).checkpoint?.kind).toBe('step_limit');

		// Non-empty input resolves the checkpoint instead of steering core.
		expect(await chat.sendMessage('focus on primary sources')).toBe(true);
		await turn;

		expect(seen.decision).toEqual({
			action: 'continue',
			steering: { text: 'focus on primary sources', images: [] }
		});
		expect(steer.calls).toEqual([]);
		expect(chat.getRun(id).checkpoint).toBeNull();
		expect(chat.getActiveConversation()?.messages.at(-1)?.content).toBe('steered answer');
	});

	it('resolves wrap_up cleanly via resolveCheckpoint and clears checkpoint on cancelGeneration', async () => {
		const seen = { decision: null as unknown };
		await checkpointTurn(
			{ kind: 'step_limit', stepsTaken: 15, stepBudget: 15, stepIncrement: 15 },
			'wrapped',
			seen
		);

		const chat = await setup();
		const id = chat.createConversation();
		const turn = chat.sendMessage('go');
		await vi.waitFor(() => expect(chat.getRun(id).checkpoint?.kind).toBe('step_limit'));
		chat.resolveCheckpoint({ action: 'wrap_up' });
		await turn;
		expect(seen.decision).toEqual({ action: 'wrap_up' });

		// Cancelling while paused aborts cleanly and clears checkpoint.
		await checkpointTurn(
			{
				kind: 'stuck',
				reason: 'repeated_tool',
				detail: 'repeated web_search 3 times',
				stepsTaken: 3
			},
			'',
			seen
		);
		const turn2 = chat.sendMessage('go again');
		await vi.waitFor(() => expect(chat.getRun(id).checkpoint?.kind).toBe('stuck'));
		chat.cancelGeneration();
		await turn2;
		expect(chat.getRun(id).checkpoint).toBeNull();
	});
});
