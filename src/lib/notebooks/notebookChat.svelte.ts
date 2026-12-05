/**
 * Each notebook's own agent chat (the Notebooks tab's side panel). Its
 * conversation is an ordinary row, `notebook-<id>`, kept out of Chat's list.
 * `haruspex-core` runs its turns (`notebook_chat_send`): it tells each one
 * which notebook it is in and what that holds, gives it the folder picked for
 * the notebook's chat or its scratch folder (`chatFolder.ts`), and holds it to
 * Settings → Notebooks → Max steps. The window hosts its own tools for the
 * turn, as Chat does, and the turn keeps going while you look at another tab.
 */
import { callRpc } from '#lib/ipc/transport.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { awaitCoreTurn } from '#lib/stores/chat/coreDriver.ts';
import type { ChatMessage } from '#lib/api.ts';
import type { CheckpointDecision, CheckpointEvent } from '#lib/agent/loop.ts';
import {
	CheckpointGate,
	registerSessionCheckpointHandler
} from '#lib/agent/loop/checkpointGate.ts';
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
}

const chats = $state<Record<string, ChatState>>({});
// Non-reactive per-notebook checkpoint gates (kept outside `$state` proxy).
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const gates = new Map<string, CheckpointGate>();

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
		checkpoint: null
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

	const unregisterCheckpoint = opts?.remote
		? () => {}
		: registerSessionCheckpointHandler(conversationId, (event, withdrawn) =>
				gateFor(notebookId).prompt(event, abort.signal, withdrawn)
			);
	let hosted: HostedTurn | null = null;
	try {
		hosted = await hostNotebookTurn(conversationId, notebookId, s.messages);
		const desktop = hosted.desktop;
		const streamed = await awaitCoreTurn({
			sessionId: `notebook-${notebookId}`,
			signal: abort.signal,
			startTurn: async () => {
				const ack = await rpc.notebook_chat_send({
					notebookId,
					content: text,
					desktop,
					remote: opts?.remote ?? null
				});
				return ack.turnId;
			},
			cancelTurn: () => rpc.chat_cancel_turn({ conversationId: `notebook-${notebookId}` }),
			onDelta: (full) => {
				s.streaming = full;
			},
			onStep: (label) => {
				s.step = label;
			}
		});
		const answer = streamed.trim() || '(No answer.)';
		s.messages = [...s.messages, { role: 'assistant', content: answer }];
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
		emitNotebookChanged(notebookId);
	}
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
