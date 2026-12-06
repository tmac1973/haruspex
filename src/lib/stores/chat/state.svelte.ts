import type { ChatMessage } from '#lib/api.ts';
import type { AgentStopReason, CheckpointDecision, SearchStep } from '#lib/agent/turnTypes.ts';
import { SETTINGS_KEY, updateSettings } from '#lib/stores/settings.ts';
import {
	getActiveConversationId,
	getWorkingDir,
	getWorkingDirFor,
	setDefaultWorkingDirState,
	setWorkingDirState
} from '#lib/stores/session.svelte.ts';
import { resetSandbox } from '#lib/sandbox/sandbox.ts';
import { resetContextUsage, setContextUsage } from '#lib/stores/context.svelte.ts';
import { ChatRun } from '#lib/stores/chatRun.svelte.ts';
import { SvelteMap, SvelteSet } from 'svelte/reactivity';
import { getServerState } from '#lib/stores/llamaServer.svelte.ts';
import { dbSetUnread, dbSetWorkingDir } from '#lib/stores/db.ts';

export { getActiveConversationId, getWorkingDir, getWorkingDirFor };

export interface Conversation {
	id: string;
	title: string;
	messages: ChatMessage[];
	createdAt: number;
	updatedAt: number;
	contextUsage: { promptTokens: number; completionTokens: number } | null;
	searchSteps: SearchStep[];
	messageSteps: Record<number, SearchStep[]>;
	messageStats: Record<number, MessageStats>;
	messageStops: Record<number, AgentStopReason>;
	sourceUrls: string[];
	isRestoringSession: boolean;
	sessionRestoreSkipped: boolean;
	lastTurnTools?: ChatMessage[];
	memoryEnabled?: boolean;
	isRemote?: boolean;
	unread: boolean;
}

export interface MessageStats {
	tokensPerSecond: number;
	completionTokens: number;
	durationMs: number;
	elapsedMs?: number;
}

/** Turn one LLM call's timing into the per-message stats shown in the thread footer. */
export function computeMessageStats(
	s: { durationMs: number; completionTokens: number } | null,
	elapsedMs?: number
): MessageStats | null {
	if (!s || s.completionTokens <= 0 || s.durationMs <= 0) return null;
	return {
		tokensPerSecond: s.completionTokens / (s.durationMs / 1000),
		completionTokens: s.completionTokens,
		durationMs: s.durationMs,
		...(typeof elapsedMs === 'number' && elapsedMs > 0 ? { elapsedMs } : {})
	};
}

const WORKING_DIR_KEY = 'haruspex-working-dir';

export function loadSharedWorkingDir(): string | null {
	try {
		const raw = localStorage.getItem(WORKING_DIR_KEY);
		if (raw !== null) return raw || null;
		const legacy = localStorage.getItem(SETTINGS_KEY);
		if (legacy) {
			const parsed = JSON.parse(legacy);
			if (typeof parsed.defaultWorkingDir === 'string' && parsed.defaultWorkingDir) {
				return parsed.defaultWorkingDir;
			}
		}
	} catch {
		// ignore
	}
	return null;
}

let conversations = $state<Conversation[]>([]);
export const runs = new SvelteMap<string, ChatRun>();
export const IDLE = new ChatRun();
let exhaustiveResearch = $state(false);
let pendingDraft = $state<{ conversationId: string; text: string } | null>(null);
export const heldNotices = new SvelteSet<string>();
let viewedOnWeb: string | null = null;

export function getConversations(): Conversation[] {
	return conversations;
}

export function setConversations(next: Conversation[]): void {
	conversations = next;
}

export function getActiveConversation(): Conversation | undefined {
	return conversations.find((c) => c.id === getActiveConversationId());
}

export function runFor(id: string): ChatRun {
	let run = runs.get(id);
	if (!run) {
		run = new ChatRun();
		runs.set(id, run);
	}
	return run;
}

export function activeRun(): ChatRun {
	const id = getActiveConversationId();
	return (id && runs.get(id)) || IDLE;
}

export function getRun(id: string): ChatRun {
	return runs.get(id) ?? IDLE;
}

export function isAnyChatBusy(): boolean {
	for (const run of runs.values()) if (run.busy) return true;
	return false;
}

export function getActiveRun(): ChatRun {
	return activeRun();
}

export function dropSteering(index: number): void {
	const run = activeRun();
	if (run === IDLE) return;
	run.steering = run.steering.filter((_, k) => k !== index);
}

export function isActiveConversationRemembered(): boolean {
	const conv = getActiveConversation();
	return conv ? conv.memoryEnabled !== false : true;
}

export function isActiveConversationRemote(): boolean {
	return getActiveConversation()?.isRemote === true;
}

export function setWorkingDir(path: string | null, id = getActiveConversationId()): void {
	if (!id) {
		setDefaultWorkingDirState(path);
		return;
	}
	const previous = getWorkingDirFor(id);
	setWorkingDirState(id, path);
	void dbSetWorkingDir(id, path);
	if (previous !== path) void resetSandbox(id);
}

export function setDefaultWorkingDir(path: string | null): void {
	updateSettings({ chatDefaultWorkingDir: path ?? '' });
	setDefaultWorkingDirState(undefined);
}

export function getIsGenerating(): boolean {
	return activeRun().generating;
}

export function getIsWaitingForSlot(): boolean {
	return activeRun().waitingForSlot;
}

export function getStreamingContent(): string {
	return activeRun().streamingContent;
}

export function getErrorMessage(): string | null {
	return activeRun().errorMessage;
}

export function getErrorTurnId(): number | null {
	return activeRun().errorTurnId;
}

export function getLastTurnFailed(): boolean {
	return activeRun().lastTurnFailed;
}

export function getQueuedForStartup(): boolean {
	return activeRun().queuedForStartup;
}

export function getSearchSteps(): SearchStep[] {
	return getActiveConversation()?.searchSteps ?? [];
}

export function getIsCompacting(): boolean {
	return activeRun().compacting;
}

export function getContextNotice(): string | null {
	return activeRun().contextNotice;
}

export function getExhaustiveResearch(): boolean {
	return exhaustiveResearch;
}

export function setExhaustiveResearch(value: boolean): void {
	exhaustiveResearch = value;
}

export function setConversationDraft(conversationId: string, text: string): void {
	pendingDraft = { conversationId, text };
}

export function takeConversationDraft(conversationId: string): string | null {
	if (pendingDraft?.conversationId !== conversationId) return null;
	const { text } = pendingDraft;
	pendingDraft = null;
	return text;
}

export function hasConversationDraft(conversationId: string | undefined): boolean {
	return conversationId !== undefined && pendingDraft?.conversationId === conversationId;
}

export function restoreContextUsageFor(id: string | null): void {
	const conv = conversations.find((c) => c.id === id);
	if (conv?.contextUsage) {
		setContextUsage(conv.contextUsage.promptTokens, conv.contextUsage.completionTokens);
	} else {
		resetContextUsage();
	}
}

export function markConversationRead(id: string): void {
	const conv = conversations.find((c) => c.id === id);
	if (!conv?.unread) return;
	conv.unread = false;
	void dbSetUnread(id, false);
}

export function noteViewedOnWeb(id: string): void {
	viewedOnWeb = id;
	markConversationRead(id);
}

export function isConversationViewed(id: string): boolean {
	return getActiveConversationId() === id || viewedOnWeb === id;
}

export function markUnreadUnlessOpen(conversation: Conversation): void {
	if (isConversationViewed(conversation.id) || conversation.unread) return;
	conversation.unread = true;
	void dbSetUnread(conversation.id, true);
}

export function cancelGeneration(id = getActiveConversationId()): void {
	if (!id) return;
	const run = runs.get(id);
	if (run?.busy) heldNotices.add(id);
	run?.cancel();
}

export function resolveCheckpoint(
	decision: CheckpointDecision,
	conversationId: string | null = getActiveConversationId()
): void {
	if (!conversationId) return;
	runs.get(conversationId)?.resolveCheckpoint(decision);
}

let startupDispatch: ((conversation: Conversation) => Promise<void>) | null = null;

/** Register the turn runner invoked when startup-queued turns become ready. */
export function registerStartupDispatcher(
	dispatch: (conversation: Conversation) => Promise<void>
): void {
	startupDispatch = dispatch;
}

$effect.root(() => {
	$effect(() => {
		const { status, errorMessage: serverError } = getServerState();
		if (status === 'starting') return;
		for (const [id, run] of runs) {
			if (!run.queuedForStartup) continue;
			run.queuedForStartup = false;
			const conversation = conversations.find((c) => c.id === id);
			if (!conversation) continue;
			if (status === 'ready' || status === 'remote') {
				void startupDispatch?.(conversation);
			} else {
				run.fail(
					serverError ? `The model failed to start: ${serverError}` : 'The model failed to start.',
					null
				);
			}
		}
	});
});
