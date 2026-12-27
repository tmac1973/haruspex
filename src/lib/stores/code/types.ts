import type { BackendOverride, ChatMessage, Usage } from '#lib/api.ts';
import type { AgentsMd } from '#lib/ipc/gen/AgentsMd.ts';
import type { BgProcess } from '#lib/ipc/gen/BgProcess.ts';
import type { SkillDoc } from '#lib/ipc/gen/SkillDoc.ts';
import type { InferenceTicket } from '#lib/agent/inferenceQueue.svelte.ts';
import type {
	AgentStopReason,
	CheckpointEvent,
	SearchStep,
	SteeringMessage
} from '#lib/agent/turnTypes.ts';
import type { CheckpointGate } from '#lib/agent/checkpointGate.ts';
import type { SessionHelperConfig } from '#lib/code/db.ts';
import type { CodeCompaction, CodeSessionState } from '#lib/code/session.ts';
import type { LiveTurn } from '#lib/code/liveTurn.svelte.ts';
import type { SessionUsage } from '#lib/code/usageTotals.ts';
import type { ShellWait } from '#lib/code/shellBridge.ts';
import type { Prefill } from '#lib/code/fork.ts';
import type { GitStatus } from '#lib/code/git.ts';
import type { TurnWriteGuard } from '#lib/code/folders.ts';
import type { SyncedThread } from '#lib/stores/code/sync.ts';
import type { SessionPr } from '#lib/code/pr.svelte.ts';
import type { MessageStats } from '#lib/stores/chat.svelte.ts';

export type CodeSessionStatus = 'idle' | 'queued' | 'running' | 'waiting-shell';

/** A steering message the model was given, after the first `at` of the turn's steps. */
export interface DeliveredSteering {
	steer: SteeringMessage;
	at: number;
}

/** A finished background subtask's result, for the agent. */
export interface SubtaskNotice {
	id: string;
	text: string;
	/** This page has it, and no other gives it to the agent. */
	taken?: boolean;
}

/** One thing a Code session left running beside its turns. */
export interface BackgroundWork {
	sessionId: string;
	kind: 'process' | 'subtask';
	id: string;
	label: string;
	stop: () => void;
}

export interface ToldState {
	openingAt: number;
	since: number;
	branch: string | null | undefined;
	notes: { text: string; at: number }[];
}

export const BG_POLL_MS = 3000;
export const BG_TOOLS = new Set(['run_command', 'command_stop']);
export const CLEANUP_WAIT_MS = 10_000;

/** Wait for `work`, but no longer than `ms` or until `cut` settles. */
export async function waitAtMost(
	work: Promise<unknown>,
	ms: number,
	cut: Promise<void>
): Promise<boolean> {
	let timer: ReturnType<typeof setTimeout> | undefined;
	const late = new Promise<false>((resolve) => {
		timer = setTimeout(() => resolve(false), ms);
	});
	try {
		return await Promise.race([
			work.then(
				() => true,
				() => true
			),
			late,
			cut.then(() => false)
		]);
	} finally {
		clearTimeout(timer);
	}
}

export function imagesOf(m: ChatMessage): string[] {
	if (typeof m.content === 'string') return [];
	return m.content.flatMap((p) => (p.type === 'image_url' ? [p.image_url.url] : []));
}

export function userMessage(body: string, images: string[]): ChatMessage {
	if (images.length === 0) return { role: 'user', content: body };
	return {
		role: 'user',
		content: [
			...(body ? [{ type: 'text' as const, text: body }] : []),
			...images.map((url) => ({ type: 'image_url' as const, image_url: { url } }))
		]
	};
}

/** How a message is sent in a session (`sendToSession`). */
export interface SessionSendOptions {
	images?: string[];
	skill?: SkillDoc;
	remote?: boolean;
	/** It was said aloud in a conversation. */
	spoken?: boolean;
	/** It was said over the reply: an answer that is still being written ends there. */
	interrupts?: boolean;
}

/** Internal mutable host interface shared between `CodeSession` and its helper modules. */
export interface CodeSessionHost {
	readonly id: string;
	root: string;
	wslDistro: string | null;
	readonly readOnly: boolean;
	remote: boolean;
	worktree: string | null;
	readonly forkedFrom: string | null;
	forkSource: string | null | undefined;
	folderMissing: boolean;
	title: string;
	backend: BackendOverride | null;
	effort: string | null;
	helpers: string[] | null;
	helperConfig: SessionHelperConfig | null;
	mcpServers: string[] | null;
	messages: ChatMessage[];
	messageSteps: Record<number, SearchStep[]>;
	/** Finished background subtasks' results, waiting for a notification turn. */
	subtaskNotices: SubtaskNotice[];
	messageStats: Record<number, MessageStats>;
	messageStops: Record<number, AgentStopReason>;
	messageHistorySent: Record<number, string[]>;
	compaction: CodeCompaction | null;
	compacting: boolean;
	rewinding: boolean;
	status: CodeSessionStatus;
	ticket: InferenceTicket | null;
	pauseCheckpoint: CheckpointEvent | null;
	readonly checkpointGate: CheckpointGate;
	steering: SteeringMessage[];
	/** The user's last message was said aloud in a conversation, so replies are spoken. */
	spoken: boolean;
	/** The turn that runs opened with such a message, so its reply is written to be heard. */
	aloud: boolean;
	/** Words said aloud that no turn took: the next message, once the session is free. */
	unheard: SteeringMessage[];
	/** Core has admitted the session's turn and takes steering into it. */
	coreTurnLive: boolean;
	/** The turn this page last ran or followed. */
	coreTurn: string | null;
	/** The turn core says runs in the session, whichever page sent it, until it is saved. */
	runningTurn: string | null;
	/** This page follows a turn that another page sent, and saves (`followTurn.ts`). */
	followed: boolean;
	/** Steering core holds for its next step: it can no longer be taken back. */
	steeringSent: SteeringMessage[];
	steeringDelivered: DeliveredSteering[];
	returnedSteering: string[];
	returnedImages: string[];
	background: BgProcess[];
	shellWait: ShellWait | null;
	prefill: Prefill | null;
	readonly live: LiveTurn;
	searchSteps: SearchStep[];
	lastError: string | null;
	saveError: string | null;
	contextNotice: string | null;
	usage: { promptTokens: number; completionTokens: number; contextSize: number } | null;
	totals: SessionUsage;
	agentsMd: AgentsMd | null;
	projectRoot: string | null;
	git: GitStatus | null;
	readonly pr: SessionPr;
	fileNotes: { text: string; at: number }[];
	noticesSince: number;
	branchSeenByAgent: string | null | undefined;
	prEndTold: string | null;
	abortController: AbortController | null;
	turnGuard: TurnWriteGuard | null;
	saving: Promise<void>;
	/** The stored thread this one is based on (`sync.ts`). */
	synced: SyncedThread;
	pendingCheckpoint: ChatMessage[] | null;
	turnDone: Promise<void> | null;
	cutCleanup: (() => void) | null;
	named: boolean;
	/**
	 * What core names the session from after the turn being sent (its first
	 * message, or the skill it ran); `null` once it has a name.
	 */
	nameFrom: string | null;
	closed: boolean;
	flushing: boolean;
	noticesHeld: boolean;
	bgTimer: ReturnType<typeof setTimeout> | null;
	readonly busy: boolean;
	snapshot(): CodeSessionState;
	snapshotPlain<T>(value: T): T;
	persist(): Promise<void>;
	refreshGit(): Promise<void>;
	refreshBackground(): Promise<void>;
	checkFolder(): Promise<boolean>;
	flushWatchNotifications(): Promise<void>;
	sendUnheard(): void;
	/** Follow the turn another page has started meanwhile. False when there is none. */
	followNext(): boolean;
	countCall(usage: Usage, subagent?: boolean, ownModel?: boolean): void;
}
