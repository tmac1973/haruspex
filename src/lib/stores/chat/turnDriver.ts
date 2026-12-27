import { rpc } from '#lib/ipc/rpc.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import { CoreTurnStoppedError } from '#lib/stores/chat/coreTurnAwait.ts';
import { executeCoreChatTurn } from '#lib/stores/chat/coreTurnExec.ts';
import { followCoreChatTurn, takeStoppedElsewhere } from '#lib/stores/chat/followTurn.ts';
import { hasTurn, leaveStoppedTurn, trackTurn } from '#lib/stores/chat/runningTurns.ts';
import { startChatLiveSync, syncWorkingDirs } from '#lib/stores/chat/liveSync.ts';
import { CONTINUE_PROMPT } from '#lib/chat/continuePrompt.ts';
import type { SkillDoc } from '#lib/ipc/gen/SkillDoc.ts';
import {
	getActiveConversationId,
	setActiveConversationId,
	setWorkingDirState
} from '#lib/stores/session.svelte.ts';
import type { SteeringMessage } from '#lib/agent/turnTypes.ts';
import { askOpenPrompts, coreEventsOpen } from '#lib/stores/coreEventBridge.svelte.ts';
import { errMessage, isAbortError } from '#lib/utils/error.ts';
import { FAILED_STEP_RESULT, STOPPED_STEP_RESULT } from '#lib/code/commandResult.ts';
import type { ChatRun } from '#lib/stores/chatRun.svelte.ts';
import { getServerState } from '#lib/stores/llamaServer.svelte.ts';
import { showToast } from '#lib/stores/toasts.svelte.ts';
import { setChatTaskHandler } from '#lib/tasks/notices.ts';
import type { BackgroundTask } from '#lib/tasks/types.ts';
import { initTasks } from '#lib/tasks/store.svelte.ts';
import { initDb, dbAdoptWorkingDir, type DbConversationSummary } from '#lib/stores/db.ts';
import { ALL_CHAT_CAPABILITIES, type ChatSource } from '#lib/chat/source.ts';
import {
	cancelGeneration,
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
	getSearchSteps,
	getStreamingContent,
	hasConversationDraft,
	isActiveConversationRemembered,
	isActiveConversationRemote,
	loadSharedWorkingDir,
	markUnreadUnlessOpen,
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
	isCurrent,
	loadConversationMessages,
	noticeToast,
	rewindConversation,
	setActiveConversation,
	setConversationMemoryEnabled
} from '#lib/stores/chat/conversations.ts';
import {
	commitPartialOnAbort,
	keepUnansweredSteps,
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

/**
 * A task of a chat's ended. Core gives the chat its notice turn
 * (`host_tools::task_notices`), which reaches the chat as any other
 * device's turn does (`liveSync.ts`); here it is only announced.
 */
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
	markUnreadUnlessOpen(conv);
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
	startChatLiveSync(followRunningChats);
	void followRunningChats();
	void initTasks().catch((e: unknown) => console.warn('chat: could not load background tasks:', e));
}

/** Run one agent turn against the conversation's existing history. */
function runCurrentTurn(conversation: Conversation): Promise<void> {
	const exhaustive = getExhaustiveResearch();
	return trackTurn(
		conversation.id,
		runTurn(conversation, (run, signal, stats) =>
			executeCoreChatTurn(conversation, run, signal, exhaustive, stats)
		)
	);
}

/**
 * Show the turns that already run in the chats of the list, in a browser: a
 * page that was reloaded comes back to its own, with the question it waits
 * for, and one opened meanwhile finds another device's. For a turn that shows
 * here already, ask what this page didn't hear it ask.
 */
async function followRunningChats(): Promise<void> {
	if (isTauriRuntime()) return;
	try {
		await coreEventsOpen();
		for (const { conversationId } of await rpc.chat_turns_active()) {
			const conversation = getConversations().find((c) => c.id === conversationId);
			if (!conversation) continue;
			if (hasTurn(conversationId) || runFor(conversationId).busy) {
				const live = await rpc.chat_turn_live({ conversationId });
				askOpenPrompts(live?.events ?? []);
				continue;
			}
			const following = runTurn(conversation, (run, signal) =>
				followCoreChatTurn(conversation, run, signal)
			);
			void trackTurn(conversationId, following).catch((e: unknown) =>
				console.warn('chat: could not follow a running turn:', errMessage(e))
			);
		}
	} catch (e) {
		console.warn('chat: could not look for running turns:', errMessage(e));
	}
}

async function runTurn(
	conversation: Conversation,
	execute: (run: ChatRun, signal: AbortSignal, stats: TurnStats) => Promise<void>
): Promise<void> {
	const run = runFor(conversation.id);
	const signal = resetTurnState(conversation, run);
	const turnStats: TurnStats = { lastCallStats: null, startedAt: Date.now() };
	let saved: Promise<void> | undefined;
	let unheard: SteeringMessage[] = [];

	try {
		await execute(run, signal, turnStats);
	} catch (e) {
		// Core ends a stopped turn with an error like any other; the signal
		// says that the user stopped it.
		if (signal.aborted || isAbortError(e)) {
			// Deleting a chat stops its turn too: then there is nothing to keep.
			if (getConversations().some((c) => c.id === conversation.id)) {
				saved =
					commitPartialOnAbort(conversation, run, turnStats) ??
					keepUnansweredSteps(conversation, STOPPED_STEP_RESULT);
			}
		} else if (e instanceof CoreTurnStoppedError) {
			saved = takeStoppedElsewhere(conversation);
		} else {
			saved = keepUnansweredSteps(conversation, FAILED_STEP_RESULT);
			handleTurnError(run, e);
		}
	} finally {
		run.end(signal);
		conversation.updatedAt = Date.now();
		if (!run.busy) {
			const left = run.takeSteering();
			unheard = signal.aborted ? [] : left.filter((m) => m.spoken);
			run.handBack(left.filter((m) => !unheard.includes(m)));
		}
	}
	await saved;
	if (unheard.length) sendUnheard(conversation.id, run, unheard);
}

/**
 * Words said while the turn's last answer was being written: core takes no
 * more messages then. A typed one goes back to the input box, but a person who
 * is talking isn't there to send it again, so these are the next message. Not
 * waited for: the send itself waits for the turn that is ending.
 */
function sendUnheard(id: string, run: ChatRun, unheard: SteeringMessage[]): void {
	const words = unheard.map((m) => m.text).join('\n\n');
	void sendMessageTo(id, words, [], undefined, { spoken: true })
		.catch((e: unknown) => {
			console.warn('chat: spoken words were not sent:', errMessage(e));
			return false;
		})
		.then((sent) => {
			if (!sent) run.handBack(unheard);
		});
}

registerStartupDispatcher(runCurrentTurn);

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
	await leaveStoppedTurn(conversation.id);
	if (run.busy) return;
	run.spoken = false;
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

/** Tell core of a message for the running turn; false when the turn had ended. */
function steerCore(
	conversationId: string,
	{ text, images, interrupts }: SteeringMessage
): Promise<boolean> {
	return rpc
		.chat_steer_turn({
			conversationId,
			message: text,
			images: images?.length ? images : null,
			...(interrupts ? { interrupts } : {})
		})
		.catch((e: unknown) => {
			console.warn('chat: steering was not delivered:', errMessage(e));
			return false;
		});
}

/**
 * Give words said aloud to the running turn, or send them once it has ended.
 * Resolves when core has answered, so a conversation knows that what the turn
 * says next has heard them. False when the chat is busy with something else.
 */
async function steerAloud(id: string, running: ChatRun, message: SteeringMessage) {
	if (await steerCore(id, message)) return true;
	// The turn's end may have dealt with it already.
	if (!running.unsteer(message)) return true;
	if (running.generating) {
		running.sendAfterTurn(message);
		return true;
	}
	if (running.busy) return false;
	return sendMessageTo(id, message.text, [], undefined, { spoken: true });
}

/** Give the message to the chat's running turn, or null when none runs. */
function trySteerRunningChat(
	id: string | null,
	content: string,
	images: string[],
	{ spoken = false, interrupts = false }: SendOptions
): Promise<boolean> | null {
	const running = id ? runs.get(id) : undefined;
	if (!running?.busy || !id) return null;
	running.spoken = spoken;
	if (running.generating && running.checkpoint) {
		running.guide({ text: content.trim(), images });
		return Promise.resolve(true);
	}
	const steering: SteeringMessage = { text: content.trim(), images };
	if (spoken) steering.spoken = true;
	if (interrupts) steering.interrupts = true;
	running.steer(steering);
	if (spoken) return steerAloud(id, running, steering);
	void steerCore(id, steering).then((taken) => {
		// The turn ended first: hand the message back to the composer.
		if (!taken && running.unsteer(steering)) running.handBack([steering]);
	});
	return Promise.resolve(true);
}

export interface SendOptions {
	/** The message was said aloud and its reply is read aloud. */
	spoken?: boolean;
	/** It was said over the reply: an answer that is still being written ends there. */
	interrupts?: boolean;
}

/** Append the user's message to `id` (or a new conversation) and dispatch the turn. */
export async function sendMessageTo(
	id: string | null,
	content: string,
	images: string[] = [],
	skill?: SkillDoc,
	opts: SendOptions = {}
): Promise<boolean> {
	if (!content.trim() && images.length === 0) return false;
	const steered = trySteerRunningChat(id, content, images, opts);
	if (steered) return steered;
	const conversation = sendableConversation(id);
	if (!conversation) return false;
	const run = runFor(conversation.id);

	if (hasTurn(conversation.id) || !isCurrent(conversation)) {
		await leaveStoppedTurn(conversation.id);
		await loadConversationMessages(conversation.id);
		// Another send may have started a turn meanwhile.
		const joined = trySteerRunningChat(id, content, images, opts);
		if (joined) return joined;
	}
	run.contextNotice = null;
	run.spoken = opts.spoken ?? false;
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
	hasDraft: hasConversationDraft,
	takeDraft: takeConversationDraft
};
