import { renderSlashMessage, typedText } from '#lib/skills/content.ts';
import type { SkillDoc } from '#lib/ipc/gen/SkillDoc.ts';
import {
	type ChatMessage,
	messageText,
	mergeLeadingSystemMessages,
	unansweredNotice,
	withNotice
} from '#lib/api.ts';
import type { AgentStopReason, SearchStep } from '#lib/agent/loop.ts';
import type { TurnTools } from '#lib/agent/loop/turnTools.ts';
import { withoutRecalls } from '#lib/agent/recallArchive.ts';
import { chatModelView } from '#lib/agent/compaction.ts';
import {
	buildSystemPrompt,
	injectMessageHints,
	offeredToolNames
} from '#lib/agent/systemPrompt.ts';
import { beginTurn } from '#lib/debugLog.ts';
import { getSettings } from '#lib/stores/settings.ts';
import { processCitations } from '#lib/markdown.ts';
import { isFetchFailureResult } from '#lib/agent/tools/_helpers.ts';
import type { ChatRun } from '#lib/stores/chatRun.svelte.ts';
import { getServerState } from '#lib/stores/llamaServer.svelte.ts';
import { showToast } from '#lib/stores/toasts.svelte.ts';
import { dbRenameConversation, dbSaveMessage } from '#lib/stores/db.ts';
import {
	computeMessageStats,
	getConversations,
	heldNotices,
	type Conversation,
	type MessageStats
} from '#lib/stores/chat/state.svelte.ts';
import { UNTITLED, createConversation, generateTitle } from '#lib/stores/chat/conversations.ts';

/** Bookkeeping for a single in-flight turn. */
export interface TurnStats {
	lastCallStats: { durationMs: number; completionTokens: number } | null;
	startedAt: number;
}

export function extractUrlsFromSteps(steps: SearchStep[]): string[] {
	const urls: string[] = [];
	for (const step of steps) {
		if (step.toolName === 'fetch_url' && step.query) {
			if (step.status === 'done' && isFetchFailureResult(step.result)) continue;
			urls.push(step.query);
		} else if (step.toolName === 'research_url' && step.query) {
			if (step.status === 'done' && isFetchFailureResult(step.result)) continue;
			const dash = step.query.indexOf(' — ');
			urls.push(dash >= 0 ? step.query.slice(0, dash) : step.query);
		}
	}
	return [...new Set(urls)];
}

export function computeStats(stats: TurnStats): MessageStats | null {
	return computeMessageStats(stats.lastCallStats, Date.now() - stats.startedAt);
}

/** The conversation a send goes to when it may start a turn, or null if refused. */
export function sendableConversation(id: string | null): Conversation | null {
	const list = getConversations();
	if (id && !list.some((c) => c.id === id)) return null;
	const status = getServerState().status;
	if (status === 'stopped' || status === 'error') {
		showToast("The model isn't running. Check Settings → Inference backend.", { kind: 'error' });
		return null;
	}
	const target = id ?? createConversation();
	return getConversations().find((c) => c.id === target) ?? null;
}

/** A user message: plain text, or content parts when there are images. */
export function userMessageOf(text: string, images: string[]): ChatMessage {
	return {
		role: 'user',
		content: images.length
			? [
					...(text ? [{ type: 'text' as const, text }] : []),
					...images.map((url) => ({ type: 'image_url' as const, image_url: { url } }))
				]
			: text
	};
}

/** Set the conversation title on the first turn, push the user message, and persist it. */
export function finalizeUserTurn(
	conversation: Conversation,
	content: string,
	images: string[],
	skill?: SkillDoc,
	persistToDb = true
): void {
	if (conversation.title === UNTITLED && !conversation.messages.some((m) => m.role === 'user')) {
		const title = generateTitle(content || 'Image');
		conversation.title = title;
		void dbRenameConversation(conversation.id, title);
	}
	const text = skill ? renderSlashMessage(skill, content.trim()) : content.trim();
	const userMessage = userMessageOf(text, images);
	conversation.messages.push(userMessage);
	conversation.updatedAt = Date.now();
	if (persistToDb) {
		void dbSaveMessage(conversation.id, userMessage);
	}
}

/** Reset per-turn state and start a fresh turn id. Returns the abort signal. */
export function resetTurnState(conversation: Conversation, run: ChatRun): AbortSignal {
	conversation.searchSteps = [];
	conversation.sourceUrls = [];
	return run.begin(beginTurn({ id: conversation.id, title: conversation.title }));
}

/** Assemble the message array sent to the agent loop. */
export function buildApiPrompt(
	conversation: Conversation,
	workingDir: string | null,
	keepRecentTools: boolean,
	exhaustive: boolean,
	memorySection: string,
	skillsSection = '',
	turnTools?: TurnTools
): ChatMessage[] {
	const historyMessages = chatModelView(conversation.messages).filter(
		(m) => m.role !== 'tool' && !m.tool_calls
	);
	const unanswered = unansweredNotice(historyMessages);
	const s = getSettings();
	let messagesForApi: ChatMessage[] = [
		buildSystemPrompt(workingDir, {
			skillsSection,
			includeImages: s.includeImages,
			imageModels: true,
			guide: true,
			feedback: true,
			lean: s.leanMode,
			leanFileWrites: s.leanFileWrites,
			deferred: turnTools?.deferredTools,
			offered: turnTools && offeredToolNames(turnTools)
		}),
		...(unanswered ? withNotice(historyMessages, unanswered) : historyMessages)
	];

	if (keepRecentTools && conversation.lastTurnTools && conversation.lastTurnTools.length > 0) {
		const insertIdx = messagesForApi.length - 2;
		if (insertIdx >= 0 && messagesForApi[insertIdx].role === 'assistant') {
			messagesForApi = [
				...messagesForApi.slice(0, insertIdx),
				...conversation.lastTurnTools,
				...messagesForApi.slice(insertIdx)
			];
		}
	}

	messagesForApi = mergeLeadingSystemMessages(messagesForApi);
	return injectMessageHints(messagesForApi, {
		workingDir,
		exhaustiveResearch: exhaustive,
		lean: s.leanMode,
		leanFileWrites: s.leanFileWrites,
		memorySection
	});
}

/** Persist a completed assistant message, snapshot steps & stats, and clear live steps. */
export function commitMessage(
	conversation: Conversation,
	content: string,
	stats: TurnStats,
	stopReason?: AgentStopReason
): void {
	const assistantMsg: ChatMessage = { role: 'assistant', content };
	const messageIndex = conversation.messages.length;
	if (stopReason && stopReason !== 'complete') {
		conversation.messageStops[messageIndex] = stopReason;
		heldNotices.add(conversation.id);
	}
	const stepsForThisTurn = conversation.searchSteps.filter(
		(s) => s.status === 'done' && (s.result || s.thumbDataUrl || s.artifacts?.length)
	);
	if (stepsForThisTurn.length > 0) {
		conversation.messageSteps[messageIndex] = stepsForThisTurn;
	}
	const messageStats = computeStats(stats);
	if (messageStats) {
		conversation.messageStats[messageIndex] = messageStats;
	}
	conversation.messages.push(assistantMsg);
	const stepsJson = stepsForThisTurn.length > 0 ? JSON.stringify(stepsForThisTurn) : null;
	void dbSaveMessage(conversation.id, assistantMsg, stepsJson);
	conversation.searchSteps = [];
}

/** Capture tool-call / tool-result pairs from the completed turn for optional splicing. */
export function captureToolPairsForNextTurn(
	conversation: Conversation,
	appended: ChatMessage[],
	keepRecentTools: boolean
): void {
	if (keepRecentTools) {
		const toolPairs = withoutRecalls(
			appended.filter((m) => m.role === 'tool' || (m.role === 'assistant' && m.tool_calls))
		);
		conversation.lastTurnTools = toolPairs.length > 0 ? toolPairs : undefined;
	} else {
		conversation.lastTurnTools = undefined;
	}
}

/** Persist whatever content streamed before an AbortError. */
export function commitPartialOnAbort(
	conversation: Conversation,
	run: ChatRun,
	stats: TurnStats
): void {
	if (!run.streamingContent) return;
	const fetched = extractUrlsFromSteps(conversation.searchSteps);
	const { content, citedUrls } = processCitations(run.streamingContent, fetched);
	commitMessage(conversation, content, stats);
	conversation.sourceUrls = citedUrls;
}

/** The user's own recent messages, oldest first, excluding the one being sent. */
export function priorUserTexts(conversation: Conversation): string[] {
	const texts = conversation.messages
		.filter((m) => m.role === 'user')
		.map((m) => typedText(messageText(m.content)));
	return texts.slice(0, -1).slice(-2);
}

/** Text of the most recent user message — the turn being (re)run. */
export function lastUserText(conversation: Conversation): string {
	for (let i = conversation.messages.length - 1; i >= 0; i--) {
		const m = conversation.messages[i];
		if (m.role === 'user') return typedText(messageText(m.content));
	}
	return '';
}

/** Full text (including any slash-skill body) of the most recent user message. */
export function lastUserFullText(conversation: Conversation): string {
	for (let i = conversation.messages.length - 1; i >= 0; i--) {
		const m = conversation.messages[i];
		if (m.role === 'user') return messageText(m.content);
	}
	return '';
}

/** Attached image URLs/data-URLs on the most recent user message. */
export function lastUserImages(conversation: Conversation): string[] {
	for (let i = conversation.messages.length - 1; i >= 0; i--) {
		const m = conversation.messages[i];
		if (m.role !== 'user') continue;
		if (!Array.isArray(m.content)) return [];
		return m.content
			.filter(
				(p): p is { type: 'image_url'; image_url: { url: string } } =>
					p.type === 'image_url' && typeof p.image_url?.url === 'string'
			)
			.map((p) => p.image_url.url);
	}
	return [];
}
