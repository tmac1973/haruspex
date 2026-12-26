import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { ChatMessage } from '#lib/api.ts';
import type { AwaitCoreTurnOptions } from '#lib/stores/chat/coreDriver.ts';

const m = vi.hoisted(() => ({
	stored: new Map<string, unknown[]>(),
	turn: vi.fn(),
	send: vi.fn(),
	steer: vi.fn(),
	running: vi.fn(),
	changed: vi.fn()
}));

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore({
		notebook_conversation: (a) => `notebook-${String(a?.notebookId)}`
	})
);
vi.mock('#lib/stores/db.ts', () => ({
	dbLoadMessages: vi.fn(async (id: string) => [...(m.stored.get(id) ?? [])]),
	dbSaveMessage: vi.fn(async (id: string, msg: unknown) => {
		m.stored.set(id, [...(m.stored.get(id) ?? []), msg]);
	}),
	dbReplaceMessages: vi.fn(async (id: string, msgs: unknown[]) => {
		m.stored.set(id, [...msgs]);
	})
}));
vi.mock('#lib/stores/notebooks.svelte.ts', () => ({ emitNotebookChanged: m.changed }));
// The turn runs in haruspex-core; `awaitCoreTurn` is where the window waits on it.
vi.mock('#lib/stores/chat/coreDriver.ts', () => ({ awaitCoreTurn: m.turn }));
vi.mock('#lib/ipc/rpc.ts', () => ({
	rpc: {
		notebook_chat_send: m.send,
		chat_steer_turn: m.steer,
		chat_turn_running: m.running,
		chat_cancel_turn: vi.fn(async () => true)
	}
}));

import { promptSessionCheckpoint } from '#lib/agent/checkpointGate.ts';
import {
	anyNotebookChatBusy,
	clearNotebookChat,
	getNotebookChat,
	resolveNotebookCheckpoint,
	sendNotebookChat,
	steerNotebookChat,
	stopNotebookChat,
	takeReturnedNotebookChat,
	visibleMessages
} from './notebookChat.svelte.ts';

/** A fresh notebook id per test: the chats are module state. */
let n = 0;
const nextId = () => `nb${++n}`;

beforeEach(() => {
	m.stored.clear();
	m.turn.mockReset();
	m.turn.mockResolvedValue('Done.');
	m.send.mockReset();
	m.send.mockResolvedValue({ conversationId: 'c', turnId: 't1' });
	m.steer.mockReset();
	m.steer.mockResolvedValue(true);
	m.running.mockReset();
	m.running.mockResolvedValue(false);
	m.changed.mockReset();
});

describe('visibleMessages', () => {
	it('keeps the user and assistant turns that say something', () => {
		const out = visibleMessages([
			{ role: 'system', content: 'rules' },
			{ role: 'user', content: 'Plan day one' },
			{ role: 'assistant', content: '   ' },
			{ role: 'tool', content: '{"ok":true}' },
			{ role: 'assistant', content: [{ type: 'text', text: 'parts' }] },
			{ role: 'assistant', content: 'Here it is.' }
		] as ChatMessage[]);
		expect(out).toEqual([
			{ role: 'user', content: 'Plan day one' },
			{ role: 'assistant', content: 'Here it is.' }
		]);
	});
});

describe('sendNotebookChat', () => {
	it('loads the chat, runs the turn in core and shows both sides', async () => {
		const id = nextId();
		m.stored.set(`notebook-${id}`, [{ role: 'user', content: 'Earlier' }]);
		m.turn.mockImplementationOnce(async (opts: AwaitCoreTurnOptions) => {
			expect(await opts.startTurn()).toBe('t1');
			return 'Done.';
		});
		await sendNotebookChat(id, 'What is booked?');
		const chat = getNotebookChat(id);
		expect(chat.messages.map((x) => x.content)).toEqual(['Earlier', 'What is booked?', 'Done.']);
		expect(chat.busy).toBe(false);
		expect(m.turn.mock.calls[0][0].sessionId).toBe(`notebook-${id}`);
		expect(m.send).toHaveBeenCalledWith(
			expect.objectContaining({ notebookId: id, content: 'What is booked?', remote: null })
		);
		// The window hosts its own tools for the turn, as it does for Chat's.
		const hosted = m.send.mock.calls[0][0].desktop.hostedTools.map(
			(t: { function: { name: string } }) => t.function.name
		);
		expect(hosted).toContain('propose_job');
		// Core keeps the conversation; the window saves nothing of a turn that ran.
		expect(m.stored.get(`notebook-${id}`)).toHaveLength(1);
		expect(m.changed).toHaveBeenCalledWith(id);
	});

	it('shows the streamed answer and the step while the turn runs', async () => {
		const id = nextId();
		const seen: { streaming: string; step: string | null }[] = [];
		m.turn.mockImplementationOnce(async (opts: AwaitCoreTurnOptions) => {
			opts.onStep?.('Read notebook Trip');
			opts.onDelta('Half');
			const chat = getNotebookChat(id);
			seen.push({ streaming: chat.streaming, step: chat.step });
			return 'Half done.';
		});
		await sendNotebookChat(id, 'go');
		expect(seen).toEqual([{ streaming: 'Half', step: 'Read notebook Trip' }]);
		expect(getNotebookChat(id).streaming).toBe('');
		expect(getNotebookChat(id).step).toBeNull();
	});

	it('says so when the turn has no answer', async () => {
		const id = nextId();
		m.turn.mockResolvedValueOnce('  ');
		await sendNotebookChat(id, 'go');
		expect(getNotebookChat(id).messages.at(-1)).toEqual({
			role: 'assistant',
			content: '(No answer.)'
		});
	});

	it('ignores a blank message', async () => {
		await sendNotebookChat(nextId(), '   ');
		expect(m.turn).not.toHaveBeenCalled();
	});

	it('ignores a second message while a turn runs', async () => {
		const id = nextId();
		let finish: (v: string) => void = () => {};
		m.turn.mockImplementationOnce(() => new Promise((r) => (finish = r)));
		const first = sendNotebookChat(id, 'one');
		await vi.waitFor(() => expect(m.turn).toHaveBeenCalledTimes(1));
		await sendNotebookChat(id, 'two');
		finish('ok');
		await first;
		expect(m.turn).toHaveBeenCalledTimes(1);
		expect(getNotebookChat(id).messages.map((x) => x.content)).toEqual(['one', 'ok']);
	});

	it('keeps the partial answer of a stopped turn, with no error', async () => {
		const id = nextId();
		m.turn.mockImplementationOnce(async (opts: AwaitCoreTurnOptions) => {
			opts.onDelta('Half an ans');
			stopNotebookChat(id);
			expect(opts.signal.aborted).toBe(true);
			throw new DOMException('Aborted', 'AbortError');
		});
		await sendNotebookChat(id, 'go');
		const chat = getNotebookChat(id);
		expect(chat.messages.at(-1)).toEqual({ role: 'assistant', content: 'Half an ans' });
		expect(chat.error).toBeNull();
		expect(chat.streaming).toBe('');
	});

	it('reports any notebook busy while a turn runs', async () => {
		const id = nextId();
		const seen: boolean[] = [];
		m.turn.mockImplementationOnce(async () => {
			seen.push(anyNotebookChatBusy());
			return 'Done.';
		});
		await sendNotebookChat(id, 'go');
		expect(seen).toEqual([true]);
		expect(anyNotebookChatBusy()).toBe(false);
	});

	it('says why a turn failed', async () => {
		const id = nextId();
		const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
		m.turn.mockRejectedValueOnce(new Error('server went away'));
		await sendNotebookChat(id, 'go');
		expect(getNotebookChat(id).error).toBe('server went away');
		expect(getNotebookChat(id).busy).toBe(false);
		warn.mockRestore();
	});
});

describe('clearNotebookChat', () => {
	it('empties the conversation', async () => {
		const id = nextId();
		m.stored.set(`notebook-${id}`, [{ role: 'user', content: 'hello' }]);
		await sendNotebookChat(id, 'hello again');
		await clearNotebookChat(id);
		expect(m.stored.get(`notebook-${id}`)).toEqual([]);
		expect(getNotebookChat(id).messages).toEqual([]);
	});
});

describe('notebook chat mid-turn checkpoints', () => {
	it('shows core’s checkpoint, answers it with the user’s choice, and clears it after', async () => {
		const id = nextId();
		let decision: unknown = null;
		m.turn.mockImplementationOnce(async () => {
			decision = await promptSessionCheckpoint(`notebook-${id}`, {
				kind: 'step_limit',
				stepsTaken: 25,
				stepBudget: 25,
				stepIncrement: 25
			});
			return 'Organized.';
		});

		const turn = sendNotebookChat(id, 'organize');
		await vi.waitFor(() => expect(getNotebookChat(id).checkpoint?.kind).toBe('step_limit'));
		resolveNotebookCheckpoint(id, {
			action: 'continue',
			steering: { text: 'skip archived cards' }
		});
		await turn;

		expect(decision).toEqual({ action: 'continue', steering: { text: 'skip archived cards' } });
		expect(getNotebookChat(id).checkpoint).toBeNull();
	});

	it('wraps up a remote turn’s checkpoint, and clears one on stop', async () => {
		const id = nextId();
		let remoteDecision: unknown = null;
		m.turn.mockImplementationOnce(async () => {
			remoteDecision = await promptSessionCheckpoint(`notebook-${id}`, {
				kind: 'step_limit',
				stepsTaken: 25,
				stepBudget: 25,
				stepIncrement: 25
			});
			return 'Remote done.';
		});
		await sendNotebookChat(id, 'remote prompt', { remote: true });
		expect(remoteDecision).toEqual({ action: 'wrap_up' });

		const id2 = nextId();
		m.turn.mockImplementationOnce(async () => {
			await promptSessionCheckpoint(`notebook-${id2}`, {
				kind: 'stuck',
				reason: 'error_streak',
				detail: '6 consecutive tool errors',
				stepsTaken: 6
			});
			return '';
		});
		const turn2 = sendNotebookChat(id2, 'go');
		await vi.waitFor(() => expect(getNotebookChat(id2).checkpoint?.kind).toBe('stuck'));
		stopNotebookChat(id2);
		await turn2;
		expect(getNotebookChat(id2).checkpoint).toBeNull();
	});
});

describe('steerNotebookChat', () => {
	/** A turn that runs until told how it ends, and what core says of it meanwhile. */
	function heldTurn() {
		let opts!: AwaitCoreTurnOptions;
		let end!: { resolve: (answer: string) => void; reject: (e: unknown) => void };
		m.turn.mockImplementationOnce(async (o: AwaitCoreTurnOptions) => {
			opts = o;
			const ended = new Promise<string>((resolve, reject) => (end = { resolve, reject }));
			await o.startTurn();
			return ended;
		});
		return {
			answer: (text: string) => end.resolve(text),
			fail: (e: unknown) => end.reject(e),
			took: (count: number) => opts.onSteeringTaken?.(count),
			running: () => vi.waitFor(() => expect(m.send).toHaveBeenCalled())
		};
	}
	const texts = (id: string) => getNotebookChat(id).messages.map((x) => x.content);
	const waiting = (id: string) =>
		getNotebookChat(id)
			.messages.filter((x) => x.waiting)
			.map((x) => x.content);
	const sent = () => m.send.mock.calls.map(([args]) => args.content as string);
	const idle = (id: string) => vi.waitFor(() => expect(getNotebookChat(id).busy).toBe(false));

	/** The turns after a held one: core has them, and they answer at once. */
	beforeEach(() => {
		m.turn.mockImplementation(async (o: AwaitCoreTurnOptions) => {
			await o.startTurn();
			return 'Done.';
		});
	});

	it('gives the message to the running turn, and keeps it once the turn took it', async () => {
		const id = nextId();
		const turn = heldTurn();
		const first = sendNotebookChat(id, 'Organize this');
		await turn.running();
		expect(await steerNotebookChat(id, 'Skip the prices')).toBe(true);
		expect(m.steer).toHaveBeenCalledWith({
			conversationId: `notebook-${id}`,
			message: 'Skip the prices'
		});
		expect(waiting(id)).toEqual(['Skip the prices']);

		turn.took(1);
		expect(waiting(id)).toEqual([]);
		turn.answer('Organized.');
		await first;
		expect(texts(id)).toEqual(['Organize this', 'Skip the prices', 'Organized.']);
		// Core saves it, as it does the first message and the answer.
		expect(m.stored.get(`notebook-${id}`)).toBeUndefined();
		expect(sent()).toEqual(['Organize this']);
	});

	it('tells core which words were said over the reply', async () => {
		const id = nextId();
		const turn = heldTurn();
		const first = sendNotebookChat(id, 'go');
		await turn.running();
		await steerNotebookChat(id, 'How many cards?', { spoken: true, interrupts: true });
		expect(m.steer).toHaveBeenLastCalledWith({
			conversationId: `notebook-${id}`,
			message: 'How many cards?',
			interrupts: true
		});
		turn.answer('Done.');
		await first;
		await idle(id);
	});

	it('takes only as many as the turn did, oldest first', async () => {
		const id = nextId();
		const turn = heldTurn();
		const first = sendNotebookChat(id, 'go');
		await turn.running();
		await steerNotebookChat(id, 'one');
		await steerNotebookChat(id, 'two');
		turn.took(1);
		expect(waiting(id)).toEqual(['two']);
		turn.answer('Done.');
		await first;
		await idle(id);
		expect(texts(id)).toEqual(['go', 'one', 'Done.', 'two', 'Done.']);
	});

	it('sends a refused message as a new one when the turn has ended', async () => {
		const id = nextId();
		const turn = heldTurn();
		const first = sendNotebookChat(id, 'go');
		await turn.running();
		m.steer.mockResolvedValueOnce(false);
		await steerNotebookChat(id, 'And a total row');
		expect(sent()).toEqual(['go']);
		turn.answer('First.');
		await first;
		await idle(id);
		expect(sent()).toEqual(['go', 'And a total row']);
		expect(texts(id)).toEqual(['go', 'First.', 'And a total row', 'Done.']);
	});

	it('sends what core took but gave to no model call, after the answer is saved', async () => {
		const id = nextId();
		const turn = heldTurn();
		const first = sendNotebookChat(id, 'go');
		await turn.running();
		await steerNotebookChat(id, 'one');
		await steerNotebookChat(id, 'two');
		const sentWhenAsked: string[][] = [];
		m.running.mockImplementation(async () => sentWhenAsked.push(sent()) === 1);
		turn.answer('First.');
		await first;
		await idle(id);
		// Still saving at the first look: only the second lets the next one go.
		expect(sentWhenAsked).toEqual([['go'], ['go']]);
		expect(m.running).toHaveBeenCalledWith({ conversationId: `notebook-${id}`, turnId: 't1' });
		expect(sent()).toEqual(['go', 'one\n\ntwo']);
	});

	it('gives it back for the box when the turn is stopped or fails', async () => {
		const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
		const id = nextId();
		for (const stopped of [true, false]) {
			const turn = heldTurn();
			const first = sendNotebookChat(id, 'go');
			await vi.waitFor(() => expect(m.send).toHaveBeenCalledTimes(stopped ? 1 : 2));
			await steerNotebookChat(id, 'Wait');
			if (stopped) stopNotebookChat(id);
			turn.fail(new Error('no more'));
			await first;
			expect(getNotebookChat(id).busy).toBe(false);
			expect(waiting(id)).toEqual([]);
			expect(takeReturnedNotebookChat(id)).toEqual(['Wait']);
			expect(getNotebookChat(id).returned).toEqual([]);
		}
		expect(sent()).toEqual(['go', 'go']);
		warn.mockRestore();
	});

	it('waits for core to have the turn, which refuses words before that', async () => {
		const id = nextId();
		let ack!: (v: { conversationId: string; turnId: string }) => void;
		m.send.mockImplementationOnce(() => new Promise((r) => (ack = r)));
		const turn = heldTurn();
		const first = sendNotebookChat(id, 'go');
		await turn.running();
		const steered = steerNotebookChat(id, 'Early');
		await Promise.resolve();
		expect(m.steer).not.toHaveBeenCalled();
		ack({ conversationId: 'c', turnId: 't1' });
		await steered;
		expect(m.steer).toHaveBeenCalledTimes(1);
		turn.took(1);
		turn.answer('Done.');
		await first;
		expect(texts(id)).toEqual(['go', 'Early', 'Done.']);
	});

	it('gives it back when the turn never started, and tells core nothing', async () => {
		const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
		const id = nextId();
		let refuse!: (e: unknown) => void;
		m.send.mockImplementationOnce(() => new Promise((_, r) => (refuse = r)));
		heldTurn();
		const first = sendNotebookChat(id, 'go');
		await vi.waitFor(() => expect(m.send).toHaveBeenCalled());
		const steered = steerNotebookChat(id, 'Early');
		refuse(new Error('no server'));
		await Promise.all([first, steered]);
		expect(m.steer).not.toHaveBeenCalled();
		expect(getNotebookChat(id).returned).toEqual(['Early']);
		expect(getNotebookChat(id).error).toBe('no server');
		warn.mockRestore();
	});

	it('answers a checkpoint with it, and shows it in the thread', async () => {
		const id = nextId();
		let decision: unknown = null;
		m.turn.mockImplementationOnce(async () => {
			decision = await promptSessionCheckpoint(`notebook-${id}`, {
				kind: 'step_limit',
				stepsTaken: 25,
				stepBudget: 25,
				stepIncrement: 25
			});
			return 'Organized.';
		});
		const turn = sendNotebookChat(id, 'organize');
		await vi.waitFor(() => expect(getNotebookChat(id).checkpoint).not.toBeNull());
		await steerNotebookChat(id, 'Skip archived cards');
		await turn;
		expect(decision).toEqual({ action: 'continue', steering: { text: 'Skip archived cards' } });
		expect(m.steer).not.toHaveBeenCalled();
		expect(texts(id)).toEqual(['organize', 'Skip archived cards', 'Organized.']);
		expect(m.stored.get(`notebook-${id}`)).toBeUndefined();
	});

	it('sends a new message when no turn runs, and nothing for a blank one', async () => {
		const id = nextId();
		expect(await steerNotebookChat(id, 'Hello')).toBe(true);
		expect(texts(id)).toEqual(['Hello', 'Done.']);
		expect(await steerNotebookChat(id, '  ')).toBe(false);
		expect(sent()).toEqual(['Hello']);
		expect(m.steer).not.toHaveBeenCalled();
	});

	describe('said aloud', () => {
		const say = (id: string, text: string) => steerNotebookChat(id, text, { spoken: true });
		const marks = () => m.send.mock.calls.map(([args]) => args.spoken as boolean | undefined);
		const now = (id: string) => [getNotebookChat(id).spoken, getNotebookChat(id).aloud];

		it('opens a turn whose reply is written to be heard, until a message is typed', async () => {
			const id = nextId();
			expect(await say(id, 'Add a card')).toBe(true);
			expect(now(id)).toEqual([true, true]);
			await sendNotebookChat(id, 'typed');
			expect(now(id)).toEqual([false, false]);
			expect(marks()).toEqual([true, undefined]);
		});

		it('steers a typed turn, and is still said aloud when it comes too late', async () => {
			const id = nextId();
			const turn = heldTurn();
			const first = sendNotebookChat(id, 'Organize this');
			await turn.running();
			await say(id, 'Skip the prices');
			expect(now(id)).toEqual([true, false]);
			turn.answer('Organized.');
			await first;
			await idle(id);
			expect(sent()).toEqual(['Organize this', 'Skip the prices']);
			expect(marks()).toEqual([undefined, true]);
			expect(now(id)).toEqual([true, true]);
		});

		it('is the next message after a failure, and goes back to the box after Stop', async () => {
			const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
			for (const stopped of [false, true]) {
				m.send.mockClear();
				const id = nextId();
				const turn = heldTurn();
				const first = sendNotebookChat(id, 'go');
				await turn.running();
				await say(id, 'Wait');
				await steerNotebookChat(id, 'typed');
				if (stopped) stopNotebookChat(id);
				turn.fail(new Error('no more'));
				await first;
				await idle(id);
				expect(sent()).toEqual(stopped ? ['go'] : ['go', 'Wait']);
				expect(takeReturnedNotebookChat(id)).toEqual(stopped ? ['Wait', 'typed'] : ['typed']);
			}
			warn.mockRestore();
		});

		it('is not lost when two messages come while the chat is being read', async () => {
			const id = nextId();
			expect(await Promise.all([say(id, 'one'), say(id, 'two')])).toEqual([true, true]);
			await idle(id);
			expect(sent().join()).toContain('one');
			expect(texts(id).join()).toContain('two');
		});

		it('says so when the chat cannot be read', async () => {
			const { dbLoadMessages } = await import('#lib/stores/db.ts');
			vi.mocked(dbLoadMessages).mockRejectedValueOnce(new Error('db locked'));
			const { invoke } = await import('@tauri-apps/api/core');
			vi.mocked(invoke).mockRejectedValueOnce(new Error('db locked'));
			const id = nextId();
			expect(await say(id, 'Hello')).toBe(false);
			expect(getNotebookChat(id).error).toBe('db locked');
			vi.mocked(dbLoadMessages).mockReset();
			vi.mocked(dbLoadMessages).mockImplementation(
				async (key: string) => [...(m.stored.get(key) ?? [])] as ChatMessage[]
			);
		});
	});
});
