import { isCoreCutoverActive } from '#lib/ipc/coreCutover.ts';
import { runLiveCoreChatTurn } from '#lib/stores/chat/coreDriver.ts';
import { prepareTurnSkills, skillsPromptSection } from '#lib/skills/turn.ts';
import { CONTINUE_PROMPT } from '#lib/chat/continuePrompt.ts';
import type { SkillDoc } from '#lib/ipc/gen/SkillDoc.ts';
import type { ChatMessage } from '#lib/api.ts';
import { runAgentLoop } from '#lib/agent/loop.ts';
import { withInferenceSlot } from '#lib/agent/inferenceQueue.svelte.ts';
import { looksLikeFileOutputRequest } from '#lib/agent/systemPrompt.ts';
import { recallForTurn, renderMemorySection } from '#lib/agent/memory/recall.ts';
import { chatTurnMaxIterations, getSettings } from '#lib/stores/settings.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import {
	getActiveConversationId,
	getWorkingDirFor,
	setActiveConversationId,
	setWorkingDirState
} from '#lib/stores/session.svelte.ts';
import { isAbortError } from '#lib/utils/error.ts';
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
import { chatTurnTools, compactIfNeeded } from '#lib/stores/chat/compactionBridge.ts';
import {
	buildApiPrompt,
	captureToolPairsForNextTurn,
	commitPartialOnAbort,
	finalizeUserTurn,
	lastUserText,
	priorUserTexts,
	resetTurnState,
	sendableConversation,
	type TurnStats
} from '#lib/stores/chat/messages.ts';
import {
	buildAgentLoopCallbacks,
	getSourceUrls,
	handleTurnError,
	recordRecallStep,
	renderStreamingHtml
} from '#lib/stores/chat/streaming.ts';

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
	const shared = loadSharedWorkingDir();
	for (const s of db.summaries) {
		setWorkingDirState(s.id, s.working_dir === null ? shared : s.working_dir || null);
	}
	if (db.summaries.some((s) => s.working_dir === null)) void dbAdoptWorkingDir(shared);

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
	void initTasks()
		.then(() => {
			for (const owner of ownersWithNotices('chat:')) void deliverNotices(owner.slice(5));
		})
		.catch((e: unknown) => console.warn('chat: could not deliver waiting notices:', e));
}

async function executeTurnBody(
	conversation: Conversation,
	run: ChatRun,
	signal: AbortSignal,
	exhaustive: boolean,
	turnStats: TurnStats
): Promise<void> {
	const currentWorkingDir = getWorkingDirFor(conversation.id);
	const content = lastUserText(conversation);
	const { leanMode, leanFileWrites, keepRecentToolResults } = getSettings();
	const expectsFileOutput =
		!!currentWorkingDir &&
		(!leanMode || leanFileWrites) &&
		looksLikeFileOutputRequest(content, { lean: leanMode });

	const backendDescriptor = resolveBackendDescriptor();
	const activeCtxSize = backendDescriptor.contextSize;
	const recalled = await recallForTurn({
		conversationId: conversation.id,
		userMessage: content,
		priorUserTurns: priorUserTexts(conversation),
		contextSize: activeCtxSize
	});
	recordRecallStep(conversation, run.currentTurnId, recalled);

	const skills = await prepareTurnSkills({});
	const turnTools = chatTurnTools(conversation, currentWorkingDir, skills, exhaustive);
	const appended: ChatMessage[] = [];
	const messagesForApi = buildApiPrompt(
		conversation,
		currentWorkingDir,
		keepRecentToolResults,
		exhaustive,
		renderMemorySection(recalled),
		skillsPromptSection(skills),
		turnTools
	);

	run.waitingForSlot = true;
	await withInferenceSlot(
		{
			consumer: 'chat',
			signal,
			onAdmitted: () => {
				run.waitingForSlot = false;
			},
			onRequeue: (ticket) => {
				run.waitingForSlot = ticket !== null;
			}
		},
		(slot) =>
			runAgentLoop({
				messages: messagesForApi,
				turnTools,
				workingDir: currentWorkingDir,
				maxIterations: chatTurnMaxIterations(
					getSettings().chatMaxIterations,
					exhaustive,
					getSettings().chatMaxIterationsEnabled
				),
				onCheckpoint: (event) => run.awaitCheckpoint(event, signal),
				contextSize: activeCtxSize,
				scaleResponseToContext: true,
				streamToolRounds: true,
				deepResearch: exhaustive,
				expectsFileOutput,
				visionSupported: backendDescriptor.vision,
				interactive: true,
				conversationId: conversation.id,
				skills,
				signal,
				slot,
				...buildAgentLoopCallbacks(conversation, run, activeCtxSize, turnStats, exhaustive),
				onMessageAdded: (m) => appended.push(m)
			})
	);

	captureToolPairsForNextTurn(conversation, appended, keepRecentToolResults);
}

/** Run one agent turn against the conversation's existing history. */
async function runCurrentTurn(conversation: Conversation): Promise<void> {
	const run = runFor(conversation.id);
	heldNotices.delete(conversation.id);
	const signal = resetTurnState(conversation, run);
	const exhaustive = getExhaustiveResearch();
	const turnStats: TurnStats = { lastCallStats: null, startedAt: Date.now() };

	try {
		if (isCoreCutoverActive()) {
			const s = getSettings();
			const reply = await runLiveCoreChatTurn({
				conversationId: conversation.id,
				content: lastUserText(conversation),
				workdir: getWorkingDirFor(conversation.id) ?? null,
				thinkingEnabled: s.thinkingEnabled ?? null,
				reasoningEffort: s.reasoningEffort ?? null,
				customInstructions: null,
				signal,
				onDelta: (text) => {
					run.streamingContent = text;
				},
				onToolStep: (step) => {
					const idx = conversation.searchSteps.findIndex((x) => x.id === step.stepId);
					const next = {
						id: step.stepId,
						toolName: step.toolName,
						query: step.label ?? step.detail ?? step.toolName,
						status: (step.status === 'running' ? 'running' : 'done') as 'running' | 'done'
					};
					conversation.searchSteps =
						idx >= 0
							? conversation.searchSteps.map((x, i) => (i === idx ? { ...x, ...next } : x))
							: [...conversation.searchSteps, next];
				},
				onContextNotice: (detail) => (run.contextNotice = detail)
			});
			if (reply)
				conversation.messages = [...conversation.messages, { role: 'assistant', content: reply }];
		} else {
			await executeTurnBody(conversation, run, signal, exhaustive, turnStats);
		}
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

/** Append the user's message to `id` (or a new conversation) and dispatch the turn. */
export async function sendMessageTo(
	id: string | null,
	content: string,
	images: string[] = [],
	skill?: SkillDoc
): Promise<boolean> {
	if (!content.trim() && images.length === 0) return false;
	const running = id ? runs.get(id) : undefined;
	if (running?.generating && running.checkpoint) {
		running.resolveCheckpoint({ action: 'continue', steering: { text: content.trim(), images } });
		return true;
	}
	if (running?.busy) {
		running.steer({ text: content.trim(), images });
		return true;
	}
	const conversation = sendableConversation(id);
	if (!conversation) return false;
	const run = runFor(conversation.id);

	if (conversation.id !== getActiveConversationId() && conversation.messages.length === 0) {
		await loadConversationMessages(conversation.id);
	}
	run.contextNotice = null;
	await compactIfNeeded(conversation, run, content);
	finalizeUserTurn(conversation, content, images, skill);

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
