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
 * thread until the turn takes it, before its next model call. One that no
 * call took is the next message, or goes back to the input box when the turn
 * failed or was stopped.
 */
import { callRpc } from '#lib/ipc/transport.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { awaitCoreTurn } from '#lib/stores/chat/coreDriver.ts';
import type { ChatMessage } from '#lib/api.ts';
import type { CheckpointDecision, CheckpointEvent } from '#lib/agent/turnTypes.ts';
import { CheckpointGate, registerSessionCheckpointHandler } from '#lib/agent/checkpointGate.ts';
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
		returned: []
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

/** Keep words the agent has heard, which core doesn't save. */
function saveHeard(conversationId: string, texts: string[]): void {
	void (async () => {
		for (const content of texts) await dbSaveMessage(conversationId, { role: 'user', content });
	})().catch((e: unknown) => console.warn('notebook chat: steering was not saved:', errMessage(e)));
}

const isWaiting = (m: NotebookChatMessage) => m.waiting === true;

/** The turn took the next `count` waiting messages, oldest first. */
function steeringTaken(s: ChatState, conversationId: string, count: number): void {
	const taken = s.messages.filter(isWaiting).slice(0, count);
	s.messages = s.messages.map((m) =>
		taken.includes(m) ? { role: m.role, content: m.content } : m
	);
	saveHeard(
		conversationId,
		taken.map((m) => m.content)
	);
}

/** Take the messages the turn never took out of the thread, as it ends. */
function takeWaiting(s: ChatState): string[] {
	const left = s.messages.filter(isWaiting).map((m) => m.content);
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
 * there was nothing to send.
 */
export async function steerNotebookChat(notebookId: string, text: string): Promise<boolean> {
	if (!text.trim()) return false;
	const s = state(notebookId);
	if (!s.busy) {
		await sendNotebookChat(notebookId, text);
		return true;
	}
	if (s.checkpoint && s.conversationId) {
		s.messages = [...s.messages, { role: 'user', content: text }];
		saveHeard(s.conversationId, [text]);
		resolveNotebookCheckpoint(notebookId, { action: 'continue', steering: { text } });
		return true;
	}
	s.messages = [...s.messages, { role: 'user', content: text, waiting: true }];
	if (!(await begun.get(notebookId))) return true;
	// Refused, the turn has just ended in core. Its end is on its way here, and
	// makes this the next message with any other that still waits.
	await rpc
		.chat_steer_turn({ conversationId: `notebook-${notebookId}`, message: text })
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
		onSteeringTaken: (count) => steeringTaken(s, conversationId, count)
	});
	if (s.messages.some(isWaiting)) await answerSaved(conversationId, turnId);
	return answer.trim() || '(No answer.)';
}

/** Send a message in a notebook's chat and run the turn. */
export async function sendNotebookChat(
	notebookId: string,
	text: string,
	opts?: { remote?: boolean }
): Promise<void> {
	const s = state(notebookId);
	if (s.busy || !text.trim()) return;
	if (!s.loaded) await loadNotebookChat(notebookId);
	const conversationId = s.conversationId;
	if (!conversationId) return;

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
	let answered = false;
	try {
		hosted = await hostNotebookTurn(conversationId, notebookId, s.messages);
		const message = {
			notebookId,
			content: text,
			desktop: hosted.desktop,
			remote: opts?.remote ?? null
		};
		const answer = await runCoreTurn(s, abort.signal, message, begin);
		s.messages = [...s.messages, { role: 'assistant', content: answer }];
		answered = !abort.signal.aborted;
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
	passOnWaiting(s, notebookId, answered);
}

/**
 * What the ended turn never took: the next message, or back to the input box
 * when the turn failed or was stopped. Core takes no more words once it has
 * started a turn's last model call, so most of what is sent while an answer
 * is written comes here.
 */
function passOnWaiting(s: ChatState, notebookId: string, answered: boolean): void {
	const left = takeWaiting(s);
	if (!answered) s.returned = [...s.returned, ...left];
	else if (left.length) void sendNotebookChat(notebookId, left.join('\n\n'));
}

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
