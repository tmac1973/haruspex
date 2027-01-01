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
 *
 * In a browser, a chat whose turn runs already (sent before the page was
 * reloaded, or from another device) shows it from where it is (`followRunning`).
 */
import { callRpc } from '#lib/ipc/transport.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { awaitCoreTurn } from '#lib/stores/chat/coreDriver.ts';
import {
	CoreTurnLostError,
	CoreTurnStoppedError,
	type AwaitCoreTurnOptions
} from '#lib/stores/chat/coreTurnAwait.ts';
import { answerSaved, stopperSaved } from '#lib/stores/chat/turnSaved.ts';
import {
	askOpenPrompts,
	coreEventsOpen,
	registerCoreEventListener,
	registerResyncListener
} from '#lib/stores/coreEventBridge.svelte.ts';
import type { ChatTurnLive } from '#lib/ipc/gen/ChatTurnLive.ts';
import type { CheckpointDecision, CheckpointEvent } from '#lib/agent/turnTypes.ts';
import { CheckpointGate, registerSessionCheckpointHandler } from '#lib/agent/checkpointGate.ts';
import { dbLoadMessages, dbReplaceMessages, dbSaveMessage } from '#lib/stores/db.ts';
import { startHostedTurn, type HostedTurn } from '#lib/delegates/hostedTools.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import { chatWorkingDir } from '#lib/notebooks/chatFolder.ts';
import {
	isWaiting,
	visibleMessages,
	withTaken,
	type NotebookChatMessage
} from '#lib/notebooks/chatMessages.ts';
import { emitNotebookChanged } from '#lib/stores/notebooks.svelte.ts';
import { errMessage } from '#lib/utils/error.ts';

export { visibleMessages, type NotebookChatMessage };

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

/** A notebook's chat is the conversation with this and the notebook's id. */
const CHAT_PREFIX = 'notebook-';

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

export async function loadNotebookChat(notebookId: string): Promise<void> {
	const s = state(notebookId);
	if (s.loaded || s.busy) return;
	try {
		s.conversationId = await callRpc<string>('notebook_conversation', { notebookId });
		s.messages = visibleMessages(await dbLoadMessages(s.conversationId));
		s.loaded = true;
	} catch (e) {
		s.error = errMessage(e);
		return;
	}
	watchRunning();
	await followRunning(notebookId);
}

/** Set up the tools this window hosts for a notebook chat turn. */
async function hostNotebookTurn(conversationId: string, notebookId: string): Promise<HostedTurn> {
	if (!isTauriRuntime()) return { desktop: null, end: () => {} };
	const workingDir = await chatWorkingDir(notebookId);
	const vision = resolveBackendDescriptor().vision;
	return startHostedTurn(
		conversationId,
		{ workingDir, visionSupported: vision, interactive: true, conversationId },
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
	if (!s.busy && (await sendNotebookChat(notebookId, text, { spoken }))) return true;
	// Not sent: another message got in first, or the chat couldn't be read.
	if (!s.busy) return false;
	s.spoken = spoken;
	if (s.checkpoint) {
		s.messages = [...s.messages, { role: 'user', content: text }];
		resolveNotebookCheckpoint(notebookId, { action: 'continue', steering: { text } });
		return true;
	}
	const waiting: NotebookChatMessage = { role: 'user', content: text, waiting: true };
	s.messages = [...s.messages, spoken ? { ...waiting, spoken } : waiting];
	if (!(await begun.get(notebookId))) return true;
	// Refused, the turn has just ended in core. Its end is on its way here, and
	// makes this the next message with any other that still waits.
	await rpc
		.chat_steer_turn({
			conversationId: `${CHAT_PREFIX}${notebookId}`,
			message: text,
			...(interrupts ? { interrupts } : {})
		})
		.catch((e: unknown) => {
			console.warn('notebook chat: steering was not delivered:', errMessage(e));
		});
	return true;
}

/** How a turn shows in the panel as it runs. */
function turnView(s: ChatState, conversationId: string) {
	return {
		sessionId: conversationId,
		cancelTurn: () => rpc.chat_cancel_turn({ conversationId }),
		onDelta: (full) => {
			s.streaming = full;
		},
		onStep: (label) => {
			s.step = label;
		},
		onSteeringTaken: (count, said) => {
			s.messages = withTaken(s.messages, count, said);
		}
	} satisfies Partial<AwaitCoreTurnOptions>;
}

/** Run one turn in core: its answer, once core has it. */
async function runCoreTurn(
	s: ChatState,
	signal: AbortSignal,
	send: Parameters<typeof rpc.notebook_chat_send>[0],
	begin: (inCore: boolean) => void
): Promise<string> {
	const conversationId = `${CHAT_PREFIX}${send.notebookId}`;
	let turnId = '';
	const answer = await awaitCoreTurn({
		...turnView(s, conversationId),
		signal,
		startTurn: async () => {
			turnId = (await rpc.notebook_chat_send(send)).turnId;
			begin(true);
			return turnId;
		}
	});
	if (s.messages.some(isWaiting)) await answerSaved(conversationId, turnId);
	return answer.trim() || '(No answer.)';
}

/** Follow the turn that core runs already. The chat is read again at its end. */
async function followCoreTurn(
	s: ChatState,
	conversationId: string,
	signal: AbortSignal,
	begin: (inCore: boolean) => void
): Promise<null> {
	let live: ChatTurnLive | null = null;
	let caughtUp = false;
	const view = turnView(s, conversationId);
	/** The thread as saved, and after it what still waits. */
	const read = async () => {
		const saved = visibleMessages(await dbLoadMessages(conversationId));
		s.messages = [...saved, ...s.messages.filter(isWaiting)];
	};
	try {
		await awaitCoreTurn({
			...view,
			signal,
			startTurn: async () => {
				live = await rpc.chat_turn_live({ conversationId });
				// It has ended meanwhile.
				if (!live) throw new CoreTurnLostError();
				await read();
				begin(true);
				return live.turnId;
			},
			tape: () => live,
			isRunning: (turnId) => rpc.chat_turn_running({ conversationId, turnId }),
			// Those it took before are in the thread as it was read.
			onSteeringTaken: (count, messages) => {
				if (caughtUp) view.onSteeringTaken(count, messages);
			},
			onCaughtUp: () => {
				caughtUp = true;
				askOpenPrompts(live?.events ?? []);
			}
		});
	} catch (e) {
		if (!(e instanceof CoreTurnLostError)) throw e;
	}
	const turnId = (live as ChatTurnLive | null)?.turnId;
	if (turnId) await answerSaved(conversationId, turnId);
	await read();
	return null;
}

/**
 * Show the turn that runs in the notebook's chat already, in a browser. For
 * one that shows here, ask what this page didn't hear it ask.
 */
async function followRunning(notebookId: string): Promise<void> {
	const s = state(notebookId);
	const { conversationId } = s;
	if (isTauriRuntime() || !conversationId) return;
	try {
		await coreEventsOpen();
		const live = await rpc.chat_turn_live({ conversationId });
		if (!live) return;
		if (s.busy) askOpenPrompts(live.events);
		else {
			void runTurn(notebookId, conversationId, { asks: true, followed: true }, (signal, begin) =>
				followCoreTurn(s, conversationId, signal, begin)
			);
		}
	} catch (e) {
		console.warn('notebook chat: could not look for a running turn:', errMessage(e));
	}
}

/** The notebook whose chat this conversation is, or null. */
const notebookOf = (conversationId: string): string | null =>
	conversationId.startsWith(CHAT_PREFIX) ? conversationId.slice(CHAT_PREFIX.length) : null;

/**
 * Show the turns that already run in notebooks' chats, opened here or not, in
 * a browser: a reloaded page gets the Notebooks tab's dot back, and the
 * question a turn waits for.
 */
export async function followRunningNotebooks(): Promise<void> {
	if (isTauriRuntime()) return;
	watchRunning();
	try {
		await coreEventsOpen();
		for (const { conversationId } of await rpc.chat_turns_active()) {
			const id = notebookOf(conversationId);
			if (id !== null) void comeTo(id);
		}
	} catch (e) {
		console.warn('notebook chat: could not look for running turns:', errMessage(e));
	}
}

/** Show the notebook's running turn, reading its chat first if it isn't here yet. */
const comeTo = (notebookId: string): Promise<void> =>
	chats[notebookId]?.loaded ? followRunning(notebookId) : loadNotebookChat(notebookId);

let watching = false;

/**
 * Come to a turn that asks at its step limit, since the page that sent it may
 * be gone, and to one that started while this page heard nothing.
 */
function watchRunning(): void {
	if (watching || isTauriRuntime()) return;
	watching = true;
	registerCoreEventListener((event) => {
		if (event.type !== 'promptRequest' || event.kind !== 'request_checkpoint') return;
		const id = notebookOf(event.session_id);
		if (id !== null && !chats[id]?.busy) void comeTo(id);
	});
	registerResyncListener(() => void followRunningNotebooks());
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
	s.messages = [...s.messages, { role: 'user', content: text }];

	const asks = !opts?.remote;
	await runTurn(notebookId, conversationId, { asks, followed: false }, async (signal, begin) => {
		const hosted = await hostNotebookTurn(conversationId, notebookId);
		const message = {
			notebookId,
			content: text,
			desktop: hosted.desktop,
			remote: opts?.remote ?? null,
			...(s.aloud ? { spoken: true } : {})
		};
		try {
			return await runCoreTurn(s, signal, message, begin);
		} finally {
			hosted.end();
		}
	});
	return true;
}

/**
 * Show a turn in the panel until it ends. `execute` runs it, or follows one
 * that another page sent (`followed`), and resolves to its answer, or null
 * when the thread has that already.
 */
async function runTurn(
	notebookId: string,
	conversationId: string,
	{ asks, followed }: { asks: boolean; followed: boolean },
	execute: (signal: AbortSignal, begin: (inCore: boolean) => void) => Promise<string | null>
): Promise<void> {
	const s = state(notebookId);
	const abort = new AbortController();
	s.abort = abort;
	s.busy = true;
	s.error = null;
	s.streaming = '';
	s.step = null;
	let begin: (inCore: boolean) => void = () => {};
	begun.set(notebookId, new Promise((r) => (begin = r)));

	const unregisterCheckpoint = asks
		? registerSessionCheckpointHandler(conversationId, (event, withdrawn) =>
				gateFor(notebookId).prompt(event, abort.signal, withdrawn)
			)
		: () => {};
	let end: TurnEnd = 'failed';
	try {
		const answer = await execute(abort.signal, begin);
		if (answer !== null) s.messages = [...s.messages, { role: 'assistant', content: answer }];
		end = 'answered';
	} catch (e) {
		if (!abort.signal.aborted && e instanceof CoreTurnStoppedError) end = 'stopped';
		await keepFailedTurn(s, conversationId, e, abort.signal.aborted, followed);
	} finally {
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
}

/**
 * Keep the text that a turn had written when it failed, or was stopped. The
 * page that stopped it does (`aborted`), or for a failure the one that sent
 * it. After another page's Stop, that is this one only when nobody else has.
 */
async function keepFailedTurn(
	s: ChatState,
	conversationId: string,
	error: unknown,
	aborted: boolean,
	followed: boolean
): Promise<void> {
	const partial = s.streaming.trim();
	const elsewhere = !aborted && error instanceof CoreTurnStoppedError;
	let keep = aborted || !followed;
	if (elsewhere) {
		await stopperSaved();
		const saved = visibleMessages(await dbLoadMessages(conversationId));
		const shown = s.messages.filter((m) => !isWaiting(m)).length;
		keep &&= saved.length === shown;
		s.messages = [...saved, ...s.messages.filter(isWaiting)];
	} else if (!aborted) {
		console.warn('notebook chat turn failed', error);
		s.error = errMessage(error);
	}
	if (!partial || !keep) return;
	await dbSaveMessage(conversationId, { role: 'assistant', content: partial });
	s.messages = [...s.messages, { role: 'assistant', content: partial }];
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
