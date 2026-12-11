import { messageText, type ChatMessage } from '#lib/api.ts';
import { noteConversationLeft } from '#lib/agent/memory/scheduler.ts';
import { rehydrateImages, sweepImages } from '#lib/images/resolve.svelte.ts';
import { rehydrateAudio } from '#lib/audio/rehydrate.ts';
import {
	getActiveConversationId,
	setActiveConversationId,
	getDefaultWorkingDir,
	setDefaultWorkingDirState,
	setWorkingDirState,
	forgetWorkingDir,
	clearWorkingDirs
} from '#lib/stores/session.svelte.ts';
import { forgetChatSandboxApproval } from '#lib/stores/sandboxApproval.svelte.ts';
import { resetContextUsage } from '#lib/stores/context.svelte.ts';
import {
	dbSaveMessage,
	dbCreateConversation,
	dbRenameConversation,
	dbDeleteConversation,
	dbClearAll,
	dbLoadMessages,
	dbLoadMessageSteps,
	dbTruncateMessages,
	dbGetConversationMemoryEnabled,
	dbSetConversationMemoryEnabled,
	dbSetWorkingDir
} from '#lib/stores/db.ts';
import {
	activeRun,
	getActiveConversation,
	getConversations,
	markConversationRead,
	restoreContextUsageFor,
	runFor,
	runs,
	setConversationDraft,
	setConversations,
	type Conversation
} from '#lib/stores/chat/state.svelte.ts';
import { restoreSandboxSession } from '#lib/stores/chat/sandboxReplay.ts';

/** What a chat is called until its first message names it. */
export const UNTITLED = 'New chat';

export function generateTitle(content: string): string {
	return content.slice(0, 50).replace(/\n/g, ' ').trim() || UNTITLED;
}

/** The toast for a task that finished in a conversation that isn't open. */
export function noticeToast(title: string, label?: string): string {
	return label ? `“${label}” finished in “${title}”.` : `A task finished in “${title}”.`;
}

let noticeDeliverer: ((id: string) => Promise<void>) | null = null;

/** Register the background-notice deliverer owned by `turnDriver.ts`. */
export function setDeliverNoticesHandler(handler: (id: string) => Promise<void>): void {
	noticeDeliverer = handler;
}

async function refreshMemoryFlag(conv: Conversation): Promise<void> {
	if (conv.memoryEnabled !== undefined) return;
	conv.memoryEnabled = await dbGetConversationMemoryEnabled(conv.id);
}

/**
 * Load a chat's messages from the database, once. `fresh` reads them again
 * even when they are loaded: another client (the window, or a browser) ran
 * a turn here.
 */
export async function loadConversationMessages(
	id: string,
	opts: { fresh?: boolean } = {}
): Promise<void> {
	const conv = getConversations().find((c) => c.id === id);
	if (!conv) return;
	void refreshMemoryFlag(conv);
	if (conv.messages.length > 0 && !opts.fresh) return;
	const messages = await dbLoadMessages(id);
	const steps = await dbLoadMessageSteps(id);
	conv.messages = messages;
	conv.messageSteps = steps as typeof conv.messageSteps;

	void rehydrateImages(
		id,
		conv.messages.map((m) => messageText(m.content)),
		conv.messages.map((_m, i) => conv.messageSteps[i] ?? []),
		() => getActiveConversationId() === id
	);
	void rehydrateAudio(
		id,
		conv.messages.map((m) => messageText(m.content))
	);
}

export async function setConversationMemoryEnabled(
	conversationId: string,
	enabled: boolean
): Promise<void> {
	const conv = getConversations().find((c) => c.id === conversationId);
	if (!conv || conv.isRemote) return;
	conv.memoryEnabled = enabled;
	await dbSetConversationMemoryEnabled(conversationId, enabled);
}

/** Put a conversation created outside this store (remote web chat) into the sidebar. */
export function noteExternalConversation(id: string, title: string): void {
	const list = getConversations();
	if (list.some((c) => c.id === id)) return;
	setWorkingDirState(id, null);
	void dbSetWorkingDir(id, null);
	const now = Date.now();
	setConversations([
		{
			id,
			title,
			isRemote: true,
			memoryEnabled: false,
			messages: [],
			createdAt: now,
			updatedAt: now,
			contextUsage: null,
			searchSteps: [],
			messageSteps: {},
			messageStats: {},
			messageStops: {},
			sourceUrls: [],
			isRestoringSession: false,
			sessionRestoreSkipped: false,
			unread: false
		},
		...list
	]);
}

export function createConversation(): string {
	const id = crypto.randomUUID();
	const now = Date.now();
	getConversations().unshift({
		id,
		title: UNTITLED,
		messages: [],
		createdAt: now,
		updatedAt: now,
		contextUsage: null,
		searchSteps: [],
		messageSteps: {},
		messageStats: {},
		messageStops: {},
		sourceUrls: [],
		isRestoringSession: false,
		sessionRestoreSkipped: false,
		unread: false
	});
	const folder = getDefaultWorkingDir();
	setWorkingDirState(id, folder);
	setDefaultWorkingDirState(undefined);
	setActiveConversationId(id);
	resetContextUsage();
	void dbCreateConversation(id, UNTITLED).then(() => dbSetWorkingDir(id, folder));
	return id;
}

export function newConversationWithDraft(text: string): string {
	const id = createConversation();
	setConversationDraft(id, text);
	return id;
}

export async function setActiveConversation(id: string): Promise<void> {
	if (!getConversations().some((c) => c.id === id)) return;
	const leaving = getActiveConversationId();
	if (leaving && leaving !== id) noteConversationLeft(leaving);
	setActiveConversationId(id);
	restoreContextUsageFor(id);
	await loadConversationMessages(id);
	void restoreSandboxSession(id);
	markConversationRead(id);
	void noticeDeliverer?.(id);
}

export async function deleteConversation(id: string): Promise<void> {
	runs.get(id)?.cancel();
	runs.delete(id);
	const wasActive = getActiveConversationId() === id;
	const remaining = getConversations().filter((c) => c.id !== id);
	setConversations(remaining);
	if (wasActive) {
		setActiveConversationId(remaining.length > 0 ? remaining[0].id : null);
		restoreContextUsageFor(getActiveConversationId());
	}
	forgetChatSandboxApproval(id);
	forgetWorkingDir(id);
	await dbDeleteConversation(id);
	void sweepImages();
}

export async function renameConversation(id: string, title: string): Promise<void> {
	const conv = getConversations().find((c) => c.id === id);
	if (conv) {
		conv.title = title;
		await dbRenameConversation(id, title);
	}
}

export async function clearAllConversations(): Promise<void> {
	for (const run of runs.values()) run.cancel();
	runs.clear();
	setConversations([]);
	setActiveConversationId(null);
	clearWorkingDirs();
	await dbClearAll();
}

/** Cut conversation `id` back to its first `keep` messages: Edit and Retry. */
export async function rewindConversation(id: string | null, keep: number): Promise<boolean> {
	const conversation = id ? getConversations().find((c) => c.id === id) : undefined;
	if (!conversation || !Number.isInteger(keep) || keep < 0) return false;
	const run = runFor(conversation.id);
	if (run.busy) return false;
	if (conversation.id !== getActiveConversationId() && conversation.messages.length === 0) {
		await loadConversationMessages(conversation.id);
		if (run.busy) return false;
	}
	if (keep > conversation.messages.length) return false;
	const below = <T>(record: Record<number, T>): Record<number, T> =>
		Object.fromEntries(Object.entries(record).filter(([i]) => Number(i) < keep));
	conversation.messages = conversation.messages.slice(0, keep);
	conversation.messageSteps = below(conversation.messageSteps);
	conversation.messageStats = below(conversation.messageStats);
	conversation.messageStops = below(conversation.messageStops);
	conversation.searchSteps = [];
	conversation.sourceUrls = [];
	conversation.lastTurnTools = undefined;
	conversation.contextUsage = null;
	conversation.updatedAt = Date.now();
	if (getActiveConversationId() === conversation.id) resetContextUsage();
	run.clearError();
	await dbTruncateMessages(conversation.id, keep);
	return true;
}

/** Add a note to the conversation without a model call (e.g. `/skills`). */
export function addLocalNote(text: string): void {
	if (activeRun().busy) return;
	if (!getActiveConversationId()) createConversation();
	const conversation = getActiveConversation();
	if (!conversation) return;
	const note: ChatMessage = { role: 'assistant', content: text };
	conversation.messages.push(note);
	conversation.updatedAt = Date.now();
	void dbSaveMessage(conversation.id, note);
}
