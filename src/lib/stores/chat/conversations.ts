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
	dbLoadConversation,
	dbTruncateMessages,
	dbGetConversationMemoryEnabled,
	dbSetConversationMemoryEnabled,
	dbSetWorkingDir,
	isDbAvailable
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
import { leaveStoppedTurn } from '#lib/stores/chat/runningTurns.ts';

/** What a chat is called until its first message names it. */
export const UNTITLED = 'New chat';

export function generateTitle(content: string): string {
	return content.slice(0, 50).replace(/\n/g, ' ').trim() || UNTITLED;
}

/** The toast for a task that finished in a conversation that isn't open. */
export function noticeToast(title: string, label?: string): string {
	return label ? `“${label}” finished in “${title}”.` : `A task finished in “${title}”.`;
}

async function refreshMemoryFlag(conv: Conversation): Promise<void> {
	if (conv.memoryEnabled !== undefined) return;
	conv.memoryEnabled = await dbGetConversationMemoryEnabled(conv.id);
}

/** Whether `conv` shows what the database holds, as far as is known here. */
export function isCurrent(conv: Conversation): boolean {
	return !isDbAvailable() || (conv.loaded === true && !conv.stale);
}

/**
 * Load a chat's messages from the database, unless it has the latest.
 * `fresh` reads them again anyway. A chat whose turn runs here, or that
 * changed here during the read, keeps what it shows and stays stale: but not
 * with `running`, for a turn that another page sent.
 */
export async function loadConversationMessages(
	id: string,
	opts: { fresh?: boolean; running?: boolean } = {}
): Promise<void> {
	const conv = getConversations().find((c) => c.id === id);
	if (!conv) return;
	void refreshMemoryFlag(conv);
	if (!isDbAvailable() || (isCurrent(conv) && !opts.fresh)) return;
	const taken = () => !opts.running && runs.get(id)?.busy === true;
	if (taken()) return;
	const shown = conv.messages;
	const count = shown.length;
	// Cleared first: a turn that ends during the read marks it again.
	conv.stale = false;
	const read = await dbLoadConversation(id);
	const changedHere = conv.messages !== shown || shown.length !== count;
	if (!read || changedHere || taken()) {
		conv.stale = true;
		return;
	}
	conv.messages = read.messages;
	conv.messageSteps = read.steps as typeof conv.messageSteps;
	conv.loaded = true;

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

/** Chats made here whose row is not in the database yet. */
// Bookkeeping, never rendered: not a SvelteSet.
const saving = new Set<string>();

/** The chats a list read from now on must name, or they were deleted elsewhere. */
export function savedConversationIds(): Set<string> {
	return new Set(
		getConversations()
			.map((c) => c.id)
			.filter((id) => !saving.has(id))
	);
}

export function createConversation(): string {
	const id = crypto.randomUUID();
	const now = Date.now();
	getConversations().unshift({
		id,
		title: UNTITLED,
		messages: [],
		loaded: true,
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
	saving.add(id);
	void dbCreateConversation(id, UNTITLED).then(() => {
		saving.delete(id);
		return dbSetWorkingDir(id, folder);
	});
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
}

export async function deleteConversation(id: string): Promise<void> {
	runs.get(id)?.cancel();
	runs.delete(id);
	const wasActive = getActiveConversationId() === id;
	const remaining = getConversations().filter((c) => c.id !== id);
	setConversations(remaining);
	let opening: Promise<void> | undefined;
	if (wasActive) {
		const next = remaining.at(0)?.id ?? null;
		setActiveConversationId(next);
		restoreContextUsageFor(next);
		if (next) {
			opening = loadConversationMessages(next);
			markConversationRead(next);
		}
	}
	forgetChatSandboxApproval(id);
	forgetWorkingDir(id);
	await dbDeleteConversation(id);
	void sweepImages();
	await opening;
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

/** Whether two reads of a chat agree on its length and on what a cut at `keep` drops. */
function sameTail(a: ChatMessage[], b: ChatMessage[], keep: number): boolean {
	return (
		a.length === b.length &&
		a
			.slice(keep)
			.every(
				(m, i) =>
					m.role === b[keep + i].role && messageText(m.content) === messageText(b[keep + i].content)
			)
	);
}

/**
 * Bring a chat up to date before a cut at `keep`. False when that can't be
 * done, or when the open chat showed something else: the cut would delete
 * messages nobody saw. It shows them now, so the user can cut again.
 */
async function readyToCut(conversation: Conversation, keep: number): Promise<boolean> {
	if (isCurrent(conversation)) return true;
	const seen = conversation.messages;
	const wasOpen = getActiveConversationId() === conversation.id;
	await loadConversationMessages(conversation.id);
	if (!isCurrent(conversation)) return false;
	return !wasOpen || sameTail(seen, conversation.messages, keep);
}

/**
 * Cut conversation `id` back to its first `keep` messages: Edit and Retry.
 * False when it did not cut: its turn runs, or see `readyToCut`.
 */
export async function rewindConversation(id: string | null, keep: number): Promise<boolean> {
	const conversation = id ? getConversations().find((c) => c.id === id) : undefined;
	if (!conversation || !Number.isInteger(keep) || keep < 0) return false;
	const run = runFor(conversation.id);
	if (run.busy) return false;
	await leaveStoppedTurn(conversation.id);
	if (!(await readyToCut(conversation, keep)) || run.busy) return false;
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
