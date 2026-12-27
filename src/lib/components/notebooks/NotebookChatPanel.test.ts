import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import { flushSync, tick } from 'svelte';
import type { AwaitCoreTurnOptions } from '#lib/stores/chat/coreDriver.ts';

const h = vi.hoisted(() => ({
	/** What push-to-talk hears next. */
	heard: '',
	sent: [] as string[],
	steered: [] as string[],
	toasts: [] as string[],
	/** The turn core runs, until a test ends it. */
	turn: null as null | { opts: unknown; answer: (t: string) => void; fail: (e: Error) => void },
	onListen: null as ((e: { payload: unknown }) => void) | null,
	/** Reading a dropped document, until a test ends it. */
	read: null as ((text: string) => void) | null,
	onFiles: (() => {}) as (paths: string[]) => void
}));

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore({
		notebook_conversation: (a) => `notebook-${String(a?.notebookId)}`,
		voice_listen_start: 1,
		stop_recording: () => ({ wav: [], silent: false }),
		speech_to_text_transcribe: () => ({ text: h.heard, notice: null }),
		notebook_chat_send: (a) => {
			h.sent.push(String(a?.content));
			return { conversationId: 'c', turnId: 't1' };
		},
		chat_steer_turn: (a) => {
			h.steered.push(String(a?.message));
			return true;
		},
		chat_turn_running: false
	})
);
vi.mock('@tauri-apps/api/event', () => ({
	listen: async (name: string, handler: (e: { payload: unknown }) => void) => {
		if (name === 'voice://listen') h.onListen = handler;
		return () => {};
	},
	emit: async () => {}
}));
vi.mock('#lib/ipc/transport.ts', async (original) => ({
	...(await original<object>()),
	isTauriRuntime: () => true
}));
vi.mock('#lib/delegates/hostedTools.ts', () => ({
	startHostedTurn: () => ({ desktop: null, end: () => {} })
}));
vi.mock('#lib/stores/chat/coreDriver.ts', () => ({
	awaitCoreTurn: async (opts: AwaitCoreTurnOptions) => {
		const ended = new Promise<string>((resolve, reject) => {
			h.turn = { opts, answer: resolve, fail: reject };
		});
		await opts.startTurn();
		return ended;
	}
}));
vi.mock('#lib/stores/db.ts', () => ({
	dbLoadMessages: async () => [],
	dbSaveMessage: async () => {},
	dbReplaceMessages: async () => {}
}));
vi.mock('#lib/stores/toasts.svelte.ts', () => ({
	showToast: (message: string) => h.toasts.push(message)
}));
vi.mock('#lib/utils/fileDrop.ts', () => ({
	fileDropTarget: (_: HTMLElement, opts: { onFiles: (paths: string[]) => void }) => {
		h.onFiles = opts.onFiles;
	}
}));
vi.mock('#lib/notebooks/droppedFiles.ts', async (original) => ({
	...(await original<object>()),
	attachDocument: (path: string) =>
		new Promise((resolve) => {
			h.read = (text) => resolve({ file: {}, block: docBlock(path.split('/').pop()!, text) });
		})
}));

import NotebookChatPanel from './NotebookChatPanel.svelte';
import { getVoiceCaptureStatus, stopListening } from '#lib/audio/voiceCapture.svelte.ts';
import type { PeerNotebookChat } from '#lib/notebooks/backend.svelte.ts';

const docBlock = (name: string, text: string) =>
	`Attached document: ${name} (file: ${'a'.repeat(64)})\n\`\`\`\n${text}\n\`\`\``;

/** A fresh notebook per test: the chats are module state. */
let n = 0;

beforeEach(async () => {
	await stopListening();
	Object.assign(h, { heard: '', sent: [], steered: [], toasts: [], turn: null, read: null });
	n++;
});

function open(props: object = {}) {
	const all = { notebookId: `nb${n}`, title: 'Trip', onclose: () => {}, ...props };
	const view = render(NotebookChatPanel, { props: all });
	return { ...view, show: (next: object) => view.rerender({ ...all, ...next }) };
}
const box = () => screen.getByLabelText<HTMLTextAreaElement>('Message');
const mic = () => document.querySelector<HTMLButtonElement>('.mic-btn')!;
const button = (name: string) => screen.queryByRole<HTMLButtonElement>('button', { name });
const bubbles = () => [...document.querySelectorAll('.msg.user p')].map((p) => p.textContent);

/** Hold the mic button, say `text` and let go. */
async function pushToTalk(text: string) {
	h.heard = text;
	await fireEvent.mouseDown(mic(), { button: 0 });
	await waitFor(() => expect(getVoiceCaptureStatus()).toBe('recording'));
	await fireEvent.mouseUp(mic(), { button: 0 });
	await waitFor(() => expect(getVoiceCaptureStatus()).toBe('idle'));
	await tick();
}

async function listenConstantly() {
	await fireEvent.contextMenu(mic());
	await fireEvent.click(screen.getByRole('menuitemcheckbox', { name: /Constant listening/ }));
	await waitFor(() => expect(getVoiceCaptureStatus()).toBe('listening'));
}
let seq = 0;
async function dictate(text: string) {
	h.onListen!({ payload: { type: 'Phrase', session: 1, seq: ++seq, text } });
	await new Promise((r) => setTimeout(r));
	flushSync();
}

async function talkItem() {
	await fireEvent.contextMenu(mic());
	return screen.getByRole<HTMLButtonElement>('menuitemcheckbox', { name: /Conversation/ });
}

async function type(text: string) {
	await fireEvent.input(box(), { target: { value: text } });
}

/** A turn that runs until the test ends it. */
async function startTurn() {
	await type('Organize this');
	await fireEvent.click(button('Send')!);
	await waitFor(() => expect(h.turn).not.toBeNull());
	await tick();
}

describe('the notebook chat’s mic', () => {
	it('sends what push-to-talk heard, and leaves typed words in the box', async () => {
		open();
		await type('A half-written thought');
		await pushToTalk('Add a table of hotels.');
		await waitFor(() => expect(h.sent).toEqual(['Add a table of hotels.']));
		expect(box().value).toBe('A half-written thought');
	});

	it('dictates into the box, and “send it” sends it', async () => {
		open();
		await listenConstantly();
		await dictate('Make a checklist.');
		await dictate('Five items.');
		expect(box().value).toBe('Make a checklist. Five items.');
		expect(h.sent).toEqual([]);
		await dictate('No, four. Send it.');
		await waitFor(() => expect(h.sent).toEqual(['Make a checklist. Five items. No, four']));
		expect(box().value).toBe('');
		expect(getVoiceCaptureStatus()).toBe('listening');
	});

	it('stops listening when another notebook opens, or the panel is hidden', async () => {
		const { show, unmount } = open();
		await listenConstantly();
		await show({ notebookId: 'another' });
		await waitFor(() => expect(getVoiceCaptureStatus()).toBe('idle'));
		await listenConstantly();
		unmount();
		await waitFor(() => expect(getVoiceCaptureStatus()).toBe('idle'));
	});

	it('offers a conversation', async () => {
		open();
		expect((await talkItem()).disabled).toBe(false);
	});

	it('sends nothing while a document is read, then sends it with the words', async () => {
		open();
		h.onFiles(['/tmp/prices.pdf']);
		await screen.findByText('Reading…');
		await pushToTalk('Extract the prices.');
		expect(box().value).toBe('Extract the prices.');
		await listenConstantly();
		await dictate('As a table, send it.');
		expect(box().value).toBe('Extract the prices. As a table');
		expect(h.toasts).toContain('Couldn’t send yet — say “send it” again');
		expect(h.sent).toEqual([]);

		h.read!('Bolt 0.10');
		await screen.findByText(/prices\.pdf/);
		await dictate('Send it.');
		await waitFor(() =>
			expect(h.sent).toEqual([
				`Extract the prices. As a table\n\n${docBlock('prices.pdf', 'Bolt 0.10')}`
			])
		);
	});
});

describe('a message while the agent works', () => {
	it('goes to the running turn from the box, Send and the mic', async () => {
		open();
		await startTurn();
		expect(box().placeholder).toBe('Steer the agent…');
		expect(button('Stop')).not.toBeNull();
		expect(button('Send')!.disabled).toBe(true);

		await type('Skip the prices');
		await fireEvent.keyDown(box(), { key: 'Enter' });
		await type('And sort it');
		await fireEvent.click(button('Send')!);
		await pushToTalk('By date.');
		await waitFor(() => expect(h.steered).toEqual(['Skip the prices', 'And sort it', 'By date.']));
		expect(h.sent).toEqual(['Organize this']);
		expect(box().value).toBe('');
		expect(bubbles()).toEqual(['Organize this', 'Skip the prices', 'And sort it', 'By date.']);
		expect(document.querySelectorAll('.msg.user p.waiting')).toHaveLength(3);

		(h.turn!.opts as AwaitCoreTurnOptions).onSteeringTaken?.(3);
		await tick();
		expect(document.querySelectorAll('.msg.user p.waiting')).toHaveLength(0);
		h.turn!.answer('Done.');
		await waitFor(() => expect(button('Stop')).toBeNull());
		expect(h.sent).toEqual(['Organize this']);
	});

	it('is the next message when the turn ends without it', async () => {
		open();
		await startTurn();
		await type('And a total row');
		await fireEvent.keyDown(box(), { key: 'Enter' });
		h.turn!.answer('Organized.');
		await waitFor(() => expect(h.sent).toEqual(['Organize this', 'And a total row']));
		expect(box().value).toBe('');
	});

	it('comes back to the box, with its document, when the turn is stopped', async () => {
		open();
		await startTurn();
		h.onFiles(['/tmp/prices.pdf']);
		await screen.findByText('Reading…');
		h.read!('Bolt 0.10');
		await screen.findByText(/prices\.pdf/);
		await type('Use this too');
		await fireEvent.keyDown(box(), { key: 'Enter' });
		await waitFor(() => expect(h.steered).toHaveLength(1));
		expect(document.querySelector('.doc')).toBeNull();
		await type('typed since');

		await fireEvent.click(button('Stop')!);
		h.turn!.fail(new DOMException('Aborted', 'AbortError') as unknown as Error);
		await waitFor(() => expect(box().value).toBe('Use this too\n\ntyped since'));
		expect(document.querySelector('.doc')!.textContent).toContain('prices.pdf');
		expect(bubbles()).toEqual(['Organize this']);
		expect(h.sent).toEqual(['Organize this']);
	});
});

describe('another computer’s notebook', () => {
	const peer = (busy: boolean) => {
		const chat = {
			view: { messages: [], busy, streaming: '', step: null, error: null },
			send: vi.fn(async () => true),
			stop: vi.fn(async () => {})
		};
		return { chat, props: { peer: chat as unknown as PeerNotebookChat } };
	};

	it('gets what was said', async () => {
		const { chat, props } = peer(false);
		open(props);
		await pushToTalk('Add a card.');
		expect(chat.send).toHaveBeenCalledWith('Add a card.');
		await listenConstantly();
		await dictate('And another, send it.');
		expect(chat.send).toHaveBeenLastCalledWith('And another');
		expect(h.sent).toEqual([]);
	});

	it('has no conversation, and says so in the menu', async () => {
		open(peer(false).props);
		const item = await talkItem();
		expect(item.disabled).toBe(true);
		expect(item.title).toBe("Conversation works with this computer's sessions.");
	});

	it('leaves the words in the box when that computer didn’t take them', async () => {
		const { chat, props } = peer(false);
		let answer!: (taken: boolean) => void;
		chat.send.mockImplementation(() => new Promise((r) => (answer = r)));
		open(props);
		await type('Add the hotel');
		await fireEvent.click(button('Send')!);
		expect(chat.send).toHaveBeenCalledWith('Add the hotel');
		expect(box().value).toBe('');
		await type('typed since');
		answer(false);
		await waitFor(() => expect(box().value).toBe('Add the hotel\n\ntyped since'));
	});

	it('takes nothing while its agent works, and the words stay in the box', async () => {
		const { chat, props } = peer(true);
		open(props);
		expect(button('Send')).toBeNull();
		expect(box().placeholder).toBe('Organize these notes…');
		await pushToTalk('Add a card.');
		expect(box().value).toBe('Add a card.');
		await listenConstantly();
		await dictate('Send it.');
		expect(box().value).toBe('Add a card.');
		expect(h.toasts).toContain('Couldn’t send yet — say “send it” again');
		expect(chat.send).not.toHaveBeenCalled();
		expect(h.steered).toEqual([]);
	});
});
