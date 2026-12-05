import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { ChatMessage } from '#lib/api.ts';
import type { AwaitCoreTurnOptions } from '#lib/stores/chat/coreDriver.ts';

const m = vi.hoisted(() => ({
	stored: new Map<string, unknown[]>(),
	turn: vi.fn(),
	send: vi.fn(),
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
	rpc: { notebook_chat_send: m.send, chat_cancel_turn: vi.fn(async () => true) }
}));

import { promptSessionCheckpoint } from '#lib/agent/loop/checkpointGate.ts';
import {
	anyNotebookChatBusy,
	clearNotebookChat,
	getNotebookChat,
	resolveNotebookCheckpoint,
	sendNotebookChat,
	stopNotebookChat,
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
