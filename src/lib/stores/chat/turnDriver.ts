import { rpc } from '#lib/ipc/rpc.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import { executeCoreChatTurn } from '#lib/stores/chat/coreTurnExec.ts';
import { startChatLiveSync, syncWorkingDirs } from '#lib/stores/chat/liveSync.ts';
import { CONTINUE_PROMPT } from '#lib/chat/continuePrompt.ts';
import type { SkillDoc } from '#lib/ipc/gen/SkillDoc.ts';
import {
	getActiveConversationId,
	setActiveConversationId,
	setWorkingDirState
} from '#lib/stores/session.svelte.ts';
import { errMessage, isAbortError } from '#lib/utils/error.ts';
import type { ChatRun } from '#lib/stores/chatRun.svelte.ts';
import { getServerState } from '#lib/stores/llamaServer.svelte.ts';
import { showToast } from '#lib/stores/toasts.svelte.ts';
import { setChatTaskHandler, takeNotices } from '#lib/tasks/notices.ts';
import type { BackgroundTask } from '#lib/tasks/types.ts';
import { hasPendingNotices, initTasks, ownersWithNotices } from '#lib/tasks/store.svelte.ts';
import { initDb, dbAdoptWorkingDir, type DbConversationSummary } from '#lib/stores/db.ts';
import { ALL_CHAT_CAPABILITIES, type ChatSource } from '#lib/chat/source.ts';
import {
	cancelGeneration,
	dropSteering,
	getActiveConversation,
	getActiveRun,
	getContextNotice,
	getConversations,
	getErrorMessage,
	getErrorTurnId,
	getExhaustiveResearch,
	getIsCompacting,
	getIsGenerating,
	getIsWaitingForSlot,
	getLastTurnFailed,
	getQueuedForStartup,
	getRun,
	getSearchSteps,
	getStreamingContent,
	hasConversationDraft,
	heldNotices,
	isActiveConversationRemembered,
	isActiveConversationRemote,
	loadSharedWorkingDir,
	registerStartupDispatcher,
	resolveCheckpoint,
	runFor,
	runs,
	setConversations,
	setExhaustiveResearch,
	takeConversationDraft,
	type Conversation
} from '#lib/stores/chat/state.svelte.ts';
import {
	addLocalNote,
	createConversation,
	loadConversationMessages,
	noticeToast,
	rewindConversation,
	setActiveConversation,
	setConversationMemoryEnabled,
	setDeliverNoticesHandler
} from '#lib/stores/chat/conversations.ts';
import {
	commitPartialOnAbort,
	finalizeUserTurn,
	resetTurnState,
	sendableConversation,
	type TurnStats
} from '#lib/stores/chat/messages.ts';
import { getSourceUrls, handleTurnError, renderStreamingHtml } from '#lib/stores/chat/streaming.ts';

function queueTurnForStartup(run: ChatRun): void {
	run.queuedForStartup = true;
	run.clearError();
}

async function deliverNotices(id: string): Promise<void> {
	const owner = `chat:${id}`;
	if (getRun(id).busy || heldNotices.has(id) || !hasPendingNotices(owner)) return;
	if (!getConversations().some((c) => c.id === id)) return;
	const notice = await takeNotices(owner);
	if (notice.text) await sendMessageTo(id, notice.text, notice.images);
}

function onTaskEnded(owner: string, task?: BackgroundTask): void {
	const id = owner.slice('chat:'.length);
	const conv = getConversations().find((c) => c.id === id);
	if (!conv) return;
	if (id !== getActiveConversationId()) {
		showToast(noticeToast(conv.title, task?.label), {
			actionLabel: 'Open',
			onAction: () => void setActiveConversation(id)
		});
	}
	void deliverNotices(id);
}

export async function initChatStore(): Promise<void> {
	const db = await initDb();
	// The one folder all chats shared before each had its own lives in the
	// window's storage, so only the window hands it to the chats saved then.
	const inWindow = isTauriRuntime();
	const shared = inWindow ? loadSharedWorkingDir() : null;
	for (const s of db.summaries) {
		if (s.working_dir === null) setWorkingDirState(s.id, shared);
	}
	// The rest as the database has them, noted so live sync sees later changes.
	syncWorkingDirs(db.summaries);
	if (inWindow && db.summaries.some((s) => s.working_dir === null)) {
		void dbAdoptWorkingDir(shared);
	}

	const loaded: Conversation[] = db.summaries.map((s: DbConversationSummary) => ({
		id: s.id,
		title: s.title,
		messages: [],
		createdAt: s.created_at,
		updatedAt: s.updated_at,
		contextUsage: null,
		searchSteps: [],
		messageSteps: {},
		messageStats: {},
		messageStops: {},
		sourceUrls: [],
		isRestoringSession: false,
		sessionRestoreSkipped: false,
		unread: s.unread
	}));
	setConversations(loaded);

	if (loaded.length > 0) {
		setActiveConversationId(loaded[0].id);
		await loadConversationMessages(loaded[0].id);
	}
	setChatTaskHandler(onTaskEnded);
	startChatLiveSync();
	void initTasks()
		.then(() => {
			for (const owner of ownersWithNotices('chat:')) void deliverNotices(owner.slice(5));
		})
		.catch((e: unknown) => console.warn('chat: could not deliver waiting notices:', e));
}

/** Run one agent turn against the conversation's existing history. */
async function runCurrentTurn(conversation: Conversation): Promise<void> {
	const run = runFor(conversation.id);
	heldNotices.delete(conversation.id);
	const signal = resetTurnState(conversation, run);
	const exhaustive = getExhaustiveResearch();
	const turnStats: TurnStats = { lastCallStats: null, startedAt: Date.now() };

	try {
		await executeCoreChatTurn(conversation, run, signal, exhaustive, turnStats);
	} catch (e) {
		if (isAbortError(e)) {
			commitPartialOnAbort(conversation, run, turnStats);
		} else {
			handleTurnError(run, e);
		}
	} finally {
		run.end(signal);
		conversation.updatedAt = Date.now();
		if (!run.busy) {
			run.handBack(run.takeSteering());
			setTimeout(() => void deliverNotices(conversation.id), 0);
		}
	}
}

registerStartupDispatcher(runCurrentTurn);
setDeliverNoticesHandler(deliverNotices);

/** Resume after a turn-limit / forced stop. */
export function continueTurn(id = getActiveConversationId()): Promise<boolean> {
	return sendMessageTo(id, CONTINUE_PROMPT);
}

/** Re-run a conversation's last turn without adding a duplicate user bubble. */
export async function retryLastTurn(id = getActiveConversationId()): Promise<void> {
	const conversation = getConversations().find((c) => c.id === id);
	if (!conversation || conversation.messages.length === 0) return;
	const run = runFor(conversation.id);
	if (run.busy) return;
	if (!run.lastTurnFailed && conversation.messages.at(-1)?.role !== 'user') return;
	if (getServerState().status === 'starting') {
		queueTurnForStartup(run);
		return;
	}
	await runCurrentTurn(conversation);
}

/** Send in the open conversation, or a new one when none is open. */
export function sendMessage(
	content: string,
	images: string[] = [],
	skill?: SkillDoc
): Promise<boolean> {
	return sendMessageTo(getActiveConversationId(), content, images, skill);
}

function trySteerRunningChat(id: string | null, content: string, images: string[]): boolean {
	const running = id ? runs.get(id) : undefined;
	if (!running || !id) return false;
	if (running.generating && running.checkpoint) {
		running.resolveCheckpoint({ action: 'continue', steering: { text: content.trim(), images } });
		return true;
	}
	if (!running.busy) return false;
	const steering = { text: content.trim(), images };
	void rpc
		.chat_steer_turn({
			conversationId: id,
			message: steering.text,
			images: images.length ? images : null
		})
		.then((taken) => {
			// The turn ended first: hand the message back to the composer.
			if (!taken) running.handBack([steering]);
		})
		.catch((e: unknown) => {
			console.warn('chat: steering was not delivered:', errMessage(e));
			running.handBack([steering]);
		});
	return true;
}

/** Append the user's message to `id` (or a new conversation) and dispatch the turn. */
export async function sendMessageTo(
	id: string | null,
	content: string,
	images: string[] = [],
	skill?: SkillDoc
): Promise<boolean> {
	if (!content.trim() && images.length === 0) return false;
	if (trySteerRunningChat(id, content, images)) return true;
	const conversation = sendableConversation(id);
	if (!conversation) return false;
	const run = runFor(conversation.id);

	if (conversation.id !== getActiveConversationId() && conversation.messages.length === 0) {
		await loadConversationMessages(conversation.id);
	}
	run.contextNotice = null;
	finalizeUserTurn(conversation, content, images, skill, false);

	if (getServerState().status === 'starting') {
		queueTurnForStartup(run);
		return true;
	}

	await runCurrentTurn(conversation);
	return true;
}

/** The Chat view's source for this computer's conversations. */
export const localChatSource: ChatSource = {
	capabilities: ALL_CHAT_CAPABILITIES,
	get conversation() {
		return getActiveConversation();
	},
	get isGenerating() {
		return getIsGenerating();
	},
	get isWaitingForSlot() {
		return getIsWaitingForSlot();
	},
	get isCompacting() {
		return getIsCompacting();
	},
	get contextNotice() {
		return getContextNotice();
	},
	get streamingContent() {
		return getStreamingContent();
	},
	get errorMessage() {
		return getErrorMessage();
	},
	get errorTurnId() {
		return getErrorTurnId();
	},
	get searchSteps() {
		return getSearchSteps();
	},
	get sourceUrls() {
		return getSourceUrls();
	},
	get exhaustiveResearch() {
		return getExhaustiveResearch();
	},
	get lastTurnFailed() {
		return getLastTurnFailed();
	},
	get queuedForStartup() {
		return getQueuedForStartup();
	},
	get activeRun() {
		return getActiveRun();
	},
	get remembered() {
		return isActiveConversationRemembered();
	},
	get isRemote() {
		return isActiveConversationRemote();
	},
	renderStreamingHtml,
	setExhaustiveResearch,
	createConversation: () => void createConversation(),
	sendMessage,
	continueTurn: () => continueTurn(),
	resolveCheckpoint: (decision) => resolveCheckpoint(decision),
	cancelGeneration: () => cancelGeneration(),
	retryLastTurn: () => retryLastTurn(),
	rewind: (keep) => rewindConversation(getActiveConversationId(), keep),
	setMemoryEnabled: setConversationMemoryEnabled,
	addLocalNote,
	dropSteering,
	hasDraft: hasConversationDraft,
	takeDraft: takeConversationDraft
};
