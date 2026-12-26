import { renderSlashMessage, typedText } from '#lib/skills/content.ts';
import type { SkillDoc } from '#lib/ipc/gen/SkillDoc.ts';
import { type ChatMessage, messageText } from '#lib/api.ts';
import type { AgentStopReason, SearchStep } from '#lib/agent/turnTypes.ts';
import { beginTurn } from '#lib/debugLog.ts';
import { processCitations } from '#lib/markdown.ts';
import { isFetchFailureResult } from '#lib/agent/tools/_helpers.ts';
import type { ChatRun } from '#lib/stores/chatRun.svelte.ts';
import { getServerState } from '#lib/stores/llamaServer.svelte.ts';
import { showToast } from '#lib/stores/toasts.svelte.ts';
import { dbRenameConversation, dbSaveMessage, dbUpdateLastMessageSteps } from '#lib/stores/db.ts';
import { unansweredSteps } from '#lib/agent/steps.ts';
import { hasStreamingAnswer } from '#lib/agent/thinkStream.ts';
import {
	computeMessageStats,
	getConversations,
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

/**
 * Add a completed assistant message, snapshot steps & stats, and clear live
 * steps. Resolves once it is saved.
 */
export function commitMessage(
	conversation: Conversation,
	content: string,
	stats: TurnStats,
	stopReason?: AgentStopReason
): Promise<void> {
	const assistantMsg: ChatMessage = { role: 'assistant', content };
	const messageIndex = conversation.messages.length;
	if (stopReason && stopReason !== 'complete') {
		conversation.messageStops[messageIndex] = stopReason;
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
	conversation.searchSteps = [];
	return dbSaveMessage(conversation.id, assistantMsg, stepsJson);
}

/**
 * Keep the answer a stopped turn had written; null when it had written none
 * (reasoning alone is not an answer). Resolves once it is saved.
 */
export function commitPartialOnAbort(
	conversation: Conversation,
	run: ChatRun,
	stats: TurnStats
): Promise<void> | null {
	if (!hasStreamingAnswer(run.streamingContent)) return null;
	const fetched = extractUrlsFromSteps(conversation.searchSteps);
	const { content, citedUrls } = processCitations(run.streamingContent, fetched);
	const saved = commitMessage(conversation, content, stats);
	conversation.sourceUrls = citedUrls;
	return saved;
}

/**
 * Keep the steps of a turn that ended with no answer on the user message it
 * answered, in the database too, so the chat still shows the work it did
 * after a reload. Core saves a turn's steps only with its answer. `result`
 * is what a step still running says it ended with. Resolves once saved.
 */
export async function keepUnansweredSteps(
	conversation: Conversation,
	result: string
): Promise<void> {
	const kept = unansweredSteps(conversation.messages, conversation.searchSteps, result);
	if (!kept) return;
	conversation.messageSteps[kept.at] = kept.steps;
	conversation.searchSteps = [];
	// A message of the user's is the last saved, the one that opened the turn
	// or one it took in since: core saves no answer for a turn that gave none.
	await dbUpdateLastMessageSteps(conversation.id, JSON.stringify(kept.steps));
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
