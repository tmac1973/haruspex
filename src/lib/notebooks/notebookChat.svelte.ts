/**
 * Each notebook's own agent chat (the Notebooks tab's side panel). Its
 * conversation is an ordinary row, `notebook-<id>`, kept out of Chat's list.
 * `haruspex-core` runs its turns (`notebook_chat_send`): it tells each one
 * which notebook it is in and what that holds, gives it the folder picked for
 * the notebook's chat or its scratch folder (`chatFolder.ts`), and holds it to
 * Settings → Notebooks → Max steps. The window hosts its own tools for the
 * turn, as Chat does, and the turn keeps going while you look at another tab.
 *
 * A message sent while the agent works (`steerNotebookChat`) waits in the
 * thread until the turn takes it, before its next model call; core saves it
 * then. One that no call took is the next message, or goes back to the input
 * box when the turn failed or was stopped. What was said aloud in a conversation
 * is the next message after a failure too.
 */
import { callRpc } from '#lib/ipc/transport.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { awaitCoreTurn } from '#lib/stores/chat/coreDriver.ts';
import type { ChatMessage } from '#lib/api.ts';
import type { CheckpointDecision, CheckpointEvent } from '#lib/agent/turnTypes.ts';
import {
	CheckpointGate,
	registerCheckpointPlace,
	registerSessionCheckpointHandler
} from '#lib/agent/checkpointGate.ts';
import { registerCoreEventListener } from '#lib/stores/coreEventBridge.svelte.ts';
import { dbLoadMessages, dbReplaceMessages, dbSaveMessage } from '#lib/stores/db.ts';
import { startHostedTurn, type HostedTurn } from '#lib/delegates/hostedTools.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import { chatWorkingDir } from '#lib/notebooks/chatFolder.ts';
import { emitNotebookChanged } from '#lib/stores/notebooks.svelte.ts';
import { errMessage } from '#lib/utils/error.ts';

export interface NotebookChatMessage {
	role: 'user' | 'assistant';
	content: string;
	/** Sent into the running turn, which has not taken it yet. */
	waiting?: boolean;
	/** Said aloud in a conversation. Known only while it waits. */
	spoken?: boolean;
}

export interface NotebookSendOptions {
	remote?: boolean;
	/** The message was said aloud in a conversation. */
	spoken?: boolean;
}

interface ChatState {
	conversationId: string | null;
	messages: NotebookChatMessage[];
	loaded: boolean;
	busy: boolean;
	/** The answer so far, while a turn runs. */
	streaming: string;
	/** What the agent is doing right now ("Read notebook Speakers"). */
	step: string | null;
	error: string | null;
	abort: AbortController | null;
	checkpoint: CheckpointEvent | null;
	/** Messages a stopped or failed turn never took, for the input box to take back. */
	returned: string[];
	/** The user's last message was said aloud in a conversation, so replies are spoken. */
	spoken: boolean;
	/** The turn that runs opened with such a message, so its reply is written to be heard. */
	aloud: boolean;
}

const chats = $state<Record<string, ChatState>>({});
// Non-reactive per-notebook checkpoint gates (kept outside `$state` proxy).
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const gates = new Map<string, CheckpointGate>();
/** For each notebook's running turn: true once core has it, false when it ended before that. */
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const begun = new Map<string, Promise<boolean>>();

function gateFor(notebookId: string): CheckpointGate {
	let g = gates.get(notebookId);
	if (!g) {
		g = new CheckpointGate((event) => {
			if (chats[notebookId]) chats[notebookId].checkpoint = event;
		});
		gates.set(notebookId, g);
	}
	return g;
}

function blank(): ChatState {
	return {
		conversationId: null,
		messages: [],
		loaded: false,
		busy: false,
		streaming: '',
		step: null,
		error: null,
		abort: null,
		checkpoint: null,
		returned: [],
		spoken: false,
		aloud: false
	};
}

/** A notebook's chat state (a blank one until loaded). */
export function getNotebookChat(notebookId: string): ChatState {
	return chats[notebookId] ?? blank();
}

/** Whether any notebook's chat turn is running. Drives the Notebooks tab's dot. */
export function anyNotebookChatBusy(): boolean {
	return Object.values(chats).some((c) => c.busy);
}

function state(notebookId: string): ChatState {
	chats[notebookId] ??= blank();
	return chats[notebookId];
}

/** The user and assistant turns of a stored conversation, as the panel shows them. */
export function visibleMessages(messages: ChatMessage[]): NotebookChatMessage[] {
	const out: NotebookChatMessage[] = [];
	for (const m of messages) {
		if ((m.role === 'user' || m.role === 'assistant') && typeof m.content === 'string') {
			if (m.content.trim()) out.push({ role: m.role, content: m.content });
		}
	}
	return out;
}

export async function loadNotebookChat(notebookId: string): Promise<void> {
	const s = state(notebookId);
	if (s.loaded || s.busy) return;
	try {
		s.conversationId = await callRpc<string>('notebook_conversation', { notebookId });
		s.messages = visibleMessages(await dbLoadMessages(s.conversationId));
		s.loaded = true;
	} catch (e) {
		s.error = errMessage(e);
	}
}

/** Set up the tools this window hosts for a notebook chat turn. */
async function hostNotebookTurn(
	conversationId: string,
	notebookId: string,
	messages: ChatMessage[]
): Promise<HostedTurn> {
	if (!isTauriRuntime()) return { desktop: null, end: () => {} };
	const workingDir = await chatWorkingDir(notebookId);
	const vision = resolveBackendDescriptor().vision;
	return startHostedTurn(
		conversationId,
		{ messages, workingDir, visionSupported: vision, interactive: true, conversationId },
		{
			workingDir,
			conversationId,
			visionSupported: vision,
			deepResearch: false,
			filesWrittenThisTurn: new Set(),
			shellMode: false,
			codeMode: false,
			codeAutoApprove: false,
			interactive: true
		}
	);
}

/**
 * Core saves a turn's answer just after it says that the turn has ended. Wait
 * for that, so that a message sent at once is saved after the answer.
 */
async function answerSaved(conversationId: string, turnId: string): Promise<void> {
	for (let tries = 0; tries < 40; tries++) {
		const running = await rpc.chat_turn_running({ conversationId, turnId }).catch(() => false);
		if (!running) return;
		await new Promise((r) => setTimeout(r, 25));
	}
}

const isWaiting = (m: NotebookChatMessage) => m.waiting === true;

/** The turn took the next `count` waiting messages, oldest first. Core has saved them. */
function steeringTaken(s: ChatState, count: number): void {
	const taken = s.messages.filter(isWaiting).slice(0, count);
	s.messages = s.messages.map((m) =>
		taken.includes(m) ? { role: m.role, content: m.content } : m
	);
}

/** Take the messages the turn never took out of the thread, as it ends. */
function takeWaiting(s: ChatState): NotebookChatMessage[] {
	const left = s.messages.filter(isWaiting);
	if (left.length) s.messages = s.messages.filter((m) => !isWaiting(m));
	return left;
}

/** Take what a turn gave back for the input box, clearing it. */
export function takeReturnedNotebookChat(notebookId: string): string[] {
	const s = state(notebookId);
	const back = s.returned;
	s.returned = [];
	return back;
}

/**
 * Give a message to the notebook's running turn, or send it as a new one when
 * none runs. At a checkpoint it is the user's guidance to go on. Resolves when
 * core has answered (for a new message, when its turn has ended); false when
 * it couldn't be sent.
 */
export async function steerNotebookChat(
	notebookId: string,
	text: string,
	{ spoken = false, interrupts = false }: { spoken?: boolean; interrupts?: boolean } = {}
): Promise<boolean> {
	if (!text.trim()) return false;
	const s = state(notebookId);
	if (s.checkpoint) {
		s.spoken = spoken;
		s.messages = [...s.messages, { role: 'user', content: text }];
		resolveNotebookCheckpoint(notebookId, { action: 'continue', steering: { text } });
		return true;
	}
	if (!s.busy && (await sendNotebookChat(notebookId, text, { spoken }))) return true;
	// Not sent: another message got in first, or the chat couldn't be read.
	if (!s.busy) return false;
	s.spoken = spoken;
	const waiting: NotebookChatMessage = { role: 'user', content: text, waiting: true };
	s.messages = [...s.messages, spoken ? { ...waiting, spoken } : waiting];
	if (!(await begun.get(notebookId))) return true;
	// Refused, the turn has just ended in core. Its end is on its way here, and
	// makes this the next message with any other that still waits.
	await rpc
		.chat_steer_turn({
			conversationId: `notebook-${notebookId}`,
			message: text,
			...(interrupts ? { interrupts } : {})
		})
		.catch((e: unknown) => {
			console.warn('notebook chat: steering was not delivered:', errMessage(e));
		});
	return true;
}

/** Run one turn in core: its answer, once core has it. */
async function runCoreTurn(
	s: ChatState,
	signal: AbortSignal,
	send: Parameters<typeof rpc.notebook_chat_send>[0],
	begin: (inCore: boolean) => void
): Promise<string> {
	const conversationId = `notebook-${send.notebookId}`;
	let turnId = '';
	const answer = await awaitCoreTurn({
		sessionId: conversationId,
		signal,
		startTurn: async () => {
			turnId = (await rpc.notebook_chat_send(send)).turnId;
			begin(true);
			return turnId;
		},
		cancelTurn: () => rpc.chat_cancel_turn({ conversationId }),
		onDelta: (full) => {
			s.streaming = full;
		},
		onStep: (label) => {
			s.step = label;
		},
		onSteeringTaken: (count) => steeringTaken(s, count)
	});
	if (s.messages.some(isWaiting)) await answerSaved(conversationId, turnId);
	return answer.trim() || '(No answer.)';
}

/** Send a message in a notebook's chat and run the turn. False when it couldn't be sent. */
export async function sendNotebookChat(
	notebookId: string,
	text: string,
	opts?: NotebookSendOptions
): Promise<boolean> {
	const s = state(notebookId);
	if (!s.loaded && !s.busy) await loadNotebookChat(notebookId);
	const conversationId = s.conversationId;
	if (s.busy || !text.trim() || !conversationId) return false;
	s.spoken = s.aloud = opts?.spoken ?? false;

	const abort = new AbortController();
	s.abort = abort;
	s.busy = true;
	s.error = null;
	s.streaming = '';
	s.step = null;
	s.messages = [...s.messages, { role: 'user', content: text }];
	let begin: (inCore: boolean) => void = () => {};
	begun.set(notebookId, new Promise((r) => (begin = r)));

	const unregisterCheckpoint = opts?.remote
		? () => {}
		: registerSessionCheckpointHandler(conversationId, (event, withdrawn) =>
				gateFor(notebookId).prompt(event, abort.signal, withdrawn)
			);
	let hosted: HostedTurn | null = null;
	let end: TurnEnd = 'failed';
	try {
		hosted = await hostNotebookTurn(conversationId, notebookId, s.messages);
		const message = {
			notebookId,
			content: text,
			desktop: hosted.desktop,
			remote: opts?.remote ?? null,
			...(s.aloud ? { spoken: true } : {})
		};
		const answer = await runCoreTurn(s, abort.signal, message, begin);
		s.messages = [...s.messages, { role: 'assistant', content: answer }];
		end = 'answered';
	} catch (e) {
		const aborted = abort.signal.aborted;
		if (!aborted) console.warn('notebook chat turn failed', e);
		const partial = s.streaming.trim();
		if (partial) {
			await dbSaveMessage(conversationId, { role: 'assistant', content: partial });
			s.messages = [...s.messages, { role: 'assistant', content: partial }];
		}
		s.error = aborted ? null : errMessage(e);
	} finally {
		hosted?.end();
		unregisterCheckpoint();
		gates.get(notebookId)?.cancel();
		s.checkpoint = null;
		s.busy = false;
		s.streaming = '';
		s.step = null;
		s.abort = null;
		begin(false);
		begun.delete(notebookId);
		emitNotebookChanged(notebookId);
	}
	passOnWaiting(s, notebookId, abort.signal.aborted ? 'stopped' : end);
	return true;
}

type TurnEnd = 'answered' | 'failed' | 'stopped';

/**
 * What the ended turn never took: the next message, or back to the input box
 * when the user stopped the turn. After a failure only what was said aloud is
 * sent: a person who is talking isn't at the box to send it again. Core takes no
 * more words once it has started a turn's last model call, so most of what is
 * sent while an answer is written comes here.
 */
function passOnWaiting(s: ChatState, notebookId: string, end: TurnEnd): void {
	const left = takeWaiting(s);
	const next = left.filter((m) => end === 'answered' || (end === 'failed' && m.spoken));
	const back = left.filter((m) => !next.includes(m)).map((m) => m.content);
	if (back.length) s.returned = [...s.returned, ...back];
	if (next.length === 0) return;
	const words = next.map((m) => m.content).join('\n\n');
	void sendNotebookChat(notebookId, words, { spoken: next.some((m) => m.spoken) });
}

/** The notebook whose chat `sessionId` is. */
const notebookOf = (sessionId: string): string | null =>
	sessionId.startsWith('notebook-') ? sessionId.slice('notebook-'.length) : null;

/**
 * The step limit of a turn that another page sent, or this one before it was
 * reloaded, is asked in the notebook's chat. Browsers only, as in Chat
 * (`liveSync.ts`).
 */
registerCheckpointPlace((sessionId) => {
	const id = notebookOf(sessionId);
	if (id === null || isTauriRuntime()) return null;
	return (event, withdrawn) => {
		state(id);
		return gateFor(id).prompt(event, withdrawn);
	};
});

/** Show the answer of such a turn, once core has saved it. */
registerCoreEventListener((event) => {
	if (event.type !== 'turnComplete' || isTauriRuntime()) return;
	const id = notebookOf(event.session_id);
	const s = id === null ? undefined : chats[id];
	if (!s?.loaded || s.busy) return;
	void answerSaved(event.session_id, event.turn_id)
		.then(() => dbLoadMessages(event.session_id))
		.then((saved) => {
			if (!s.busy) s.messages = visibleMessages(saved);
		})
		.catch((e: unknown) => console.warn('notebook chat: not read again:', errMessage(e)));
});

/** Resolve an active mid-turn checkpoint on a notebook's chat turn. */
export function resolveNotebookCheckpoint(notebookId: string, decision: CheckpointDecision): void {
	gates.get(notebookId)?.resolve(decision);
}

export function stopNotebookChat(notebookId: string): void {
	gates.get(notebookId)?.cancel();
	chats[notebookId]?.abort?.abort();
}

/** Start the conversation over (the notebook itself is untouched). */
export async function clearNotebookChat(notebookId: string): Promise<void> {
	const s = state(notebookId);
	if (s.busy || !s.conversationId) return;
	await dbReplaceMessages(s.conversationId, []);
	s.messages = [];
	s.error = null;
}
