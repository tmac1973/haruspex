/**
 * Each notebook's own agent chat (the Notebooks tab's side panel). Its
 * conversation is an ordinary row, `notebook-<id>`, kept out of Chat's list;
 * every turn has the notebook's outline in its prompt and the notebook tools
 * loaded, alongside Chat's other tools, and a working folder for the file
 * tools (`chatFolder.ts`). Turns run like Remote chat's
 * (`runEphemeralTurn` in an inference slot, the history compacted to fit),
 * so a turn keeps going while you look at another tab.
 */
import { callRpc } from '#lib/ipc/transport.ts';
import { isCoreCutoverActive } from '#lib/ipc/coreCutover.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { awaitCoreTurn } from '#lib/stores/chat/coreDriver.ts';
import type { ChatMessage } from '#lib/api.ts';
import { runEphemeralTurn } from '#lib/agent/runEphemeralTurn.ts';
import type { CheckpointDecision, CheckpointEvent } from '#lib/agent/loop.ts';
import { CheckpointGate } from '#lib/agent/loop/checkpointGate.ts';
import { withInferenceSlot } from '#lib/agent/inferenceQueue.svelte.ts';
import { getDisplayLabel } from '#lib/agent/tools/registry.ts';
import { NOTEBOOK_NOTES } from '#lib/agent/tools/_familyNotes.ts';
import { cardOutline } from '#lib/agent/tools/_notebookFormat.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import { prepareHistory } from '#lib/remote/conversation.ts';
import { dbLoadMessages, dbReplaceMessages, dbSaveMessage } from '#lib/stores/db.ts';
import * as api from '#lib/notebooks/api.ts';
import { chatWorkingDir } from '#lib/notebooks/chatFolder.ts';
import { emitNotebookChanged } from '#lib/stores/notebooks.svelte.ts';
import { clampStepLimit, getSettings, notebookChatMaxIterations } from '#lib/stores/settings.ts';
import { errMessage } from '#lib/utils/error.ts';

/** How much of the notebook's outline goes in each turn's prompt. */
const OUTLINE_CHARS = 4000;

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

/** What the turn is told about the folder its file tools work in. */
const SCRATCH_NOTE =
	"The working folder is this notebook's scratch folder; the user doesn't see it. When you make a file for the user (a deck, a document, a spreadsheet), write it there, then add it to the notebook with notebook_add_card (kind attachment, path set to the file).";
const PICKED_NOTE =
	"The working folder is one the user picked for this notebook's chat. Files you make stay there; add one to the notebook with notebook_add_card (kind attachment, path) when the user wants it kept with the notes.";

/** The system text each turn adds: which notebook, what's in it, how to work in it. */
export function notebookContext(detail: api.NotebookDetail, scratch = true): string {
	const nb = detail.notebook;
	let outline = detail.cards.map(cardOutline).join('\n\n') || '(no cards yet)';
	if (outline.length > OUTLINE_CHARS) {
		outline = `${outline.slice(0, OUTLINE_CHARS)}\n…(more: use notebook_read)`;
	}
	return [
		`You are working in the user's notebook "${nb.title}" (id ${nb.id}) in the Notebooks tab. "This notebook", "my notes" and "here" mean it. Its cards as they are now:`,
		outline,
		NOTEBOOK_NOTES,
		'When the user attaches a document, its text is in their message; when you use it, also keep the file in the notebook with notebook_add_card (kind attachment, file set to the hash shown).',
		scratch ? SCRATCH_NOTE : PICKED_NOTE
	].join('\n\n');
}

function notebookStepLimit(remote?: boolean): number | null {
	const nb = getSettings().notebooks;
	const limit = notebookChatMaxIterations(nb?.chatMaxIterations, nb?.chatMaxIterationsEnabled);
	return remote ? (limit ?? clampStepLimit(nb?.chatMaxIterations, 25)) : limit;
}

function appendNotebookSteering(
	s: ChatState,
	conversationId: string,
	steers: { text: string }[]
): void {
	for (const m of steers) {
		if (!m.text.trim()) continue;
		s.messages = [...s.messages, { role: 'user', content: m.text }];
		void dbSaveMessage(conversationId, { role: 'user', content: m.text });
	}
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

	try {
		if (isCoreCutoverActive()) {
			const streamed = await awaitCoreTurn({
				sessionId: `notebook-${notebookId}`,
				signal: abort.signal,
				startTurn: async () => {
					const ack = await rpc.notebook_chat_send({ notebookId, content: text });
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
			return;
		}
		const history = await dbLoadMessages(conversationId);
		await dbSaveMessage(conversationId, { role: 'user', content: text });
		const detail = await api.getNotebook(notebookId);
		const folder = await chatWorkingDir(notebookId);
		const system = { role: 'system' as const, content: notebookContext(detail, folder.scratch) };
		const descriptor = resolveBackendDescriptor();
		const result = await withInferenceSlot(
			{ consumer: 'chat', signal: abort.signal },
			async (slot) => {
				const prepared = await prepareHistory(
					history,
					descriptor.contextSize,
					abort.signal,
					descriptor.calibrationKey
				);
				if (prepared.rewritten) {
					await dbReplaceMessages(conversationId, [
						...prepared.messages,
						{ role: 'user', content: text }
					]);
				}
				return runEphemeralTurn({
					// Merged into the system prompt (`mergeLeadingSystemMessages`).
					history: [system, ...prepared.messages],
					userMessage: text,
					workingDir: folder.dir,
					contextSize: descriptor.contextSize,
					maxIterations: notebookStepLimit(opts?.remote),
					interactive: true,
					conversationId,
					keepFamilies: ['notebooks'],
					notebookChat: { notebookId, title: detail.notebook.title },
					signal: abort.signal,
					slot,
					onCheckpoint: opts?.remote
						? undefined
						: (event) => gateFor(notebookId).prompt(event, abort.signal),
					onSteering: (steers) => appendNotebookSteering(s, conversationId, steers),
					onToolStart: (call) => {
						s.step = getDisplayLabel(call.name, call.arguments);
					},
					onToolEnd: () => {
						s.step = null;
					},
					onAssistantDelta: (full) => {
						s.streaming = full;
					}
				});
			}
		);
		const answer = result.finalText.trim() || '(No answer.)';
		await dbSaveMessage(conversationId, { role: 'assistant', content: answer });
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
