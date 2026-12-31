import { rpc } from '#lib/ipc/rpc.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import { followSessionSubtasks } from '#lib/stores/code/coreDriver.ts';
import {
	activeBackgroundSubtasks,
	markSubtasksStopped,
	settleOrphanSubtasks
} from '#lib/stores/code/coreSubtasks.ts';
import { CONTINUE_PROMPT } from '#lib/chat/continuePrompt.ts';
import type { BackendOverride, ChatMessage, Usage } from '#lib/api.ts';
import type { AgentsMd } from '#lib/ipc/gen/AgentsMd.ts';
import type { BgProcess } from '#lib/ipc/gen/BgProcess.ts';
import type { SkillDoc } from '#lib/ipc/gen/SkillDoc.ts';
import type { InferenceTicket } from '#lib/agent/inferenceQueue.svelte.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import { chooseCut } from '#lib/code/compaction.ts';
import type {
	AgentStopReason,
	CheckpointDecision,
	CheckpointEvent,
	SearchStep,
	SteeringMessage
} from '#lib/agent/turnTypes.ts';
import { CheckpointGate } from '#lib/agent/checkpointGate.ts';
import type { MessageStats } from '#lib/stores/chat.svelte.ts';
import { codeApprovalKey, resetSessionApproval } from '#lib/stores/codeCommandApproval.svelte.ts';
import { clearCodeWatches, setCodeWatchCompletionHandler } from '#lib/shell/backgroundWatch.ts';
import { setTaskHandler } from '#lib/tasks/notices.ts';
import { initTasks } from '#lib/tasks/store.svelte.ts';
import {
	decodeAgentBranch,
	updateCodeSessionMeta,
	type CodeSessionMetaPatch,
	type CodeSessionRecord,
	type SessionHelperConfig
} from '#lib/code/db.ts';
import {
	decodeCodeSession,
	type CodeCompaction,
	type CodeSessionState
} from '#lib/code/session.ts';
import type { PendingToolCall } from '#lib/code/pendingCall.ts';
import { LiveTurn } from '#lib/code/liveTurn.svelte.ts';
import { emptyUsage, type SessionUsage } from '#lib/code/usageTotals.ts';
import { setShellWaitListener, type ShellWait } from '#lib/code/shellBridge.ts';
import { isUnsetTitle } from '#lib/code/sessionList.ts';
import type { RewindFile, RewindReport } from '#lib/code/checkpoints.ts';
import {
	ALL_CAPABILITIES,
	BROWSER_CAPABILITIES,
	type CodeSessionView
} from '#lib/code/sessionView.ts';
import type { GitStatus } from '#lib/code/git.ts';
import { releaseFolder, type TurnWriteGuard } from '#lib/code/folders.ts';
import { SessionPr } from '#lib/code/pr.svelte.ts';
import { addToDraftOf, type Prefill } from '#lib/code/draft.ts';
import { SessionDeploy } from '#lib/code/sessionDeploy.svelte.ts';
import type {
	CodeSessionHost,
	CodeSessionStatus,
	DeliveredSteering,
	SubtaskNotice
} from '#lib/stores/code/types.ts';
import { followNext } from '#lib/stores/code/followTurn.ts';
import { hostFiles } from '#lib/stores/code/hostFiles.ts';
import { showThread, syncedFrom, type SyncedThread } from '#lib/stores/code/sync.ts';
import {
	compactSessionNow,
	enqueueSessionSave,
	planSessionRewind,
	rewindSession
} from '#lib/stores/code/checkpoints.ts';
import {
	checkSessionFolder,
	moveSessionTo,
	refreshSessionBackground,
	refreshSessionGit,
	stopSessionBackground
} from '#lib/stores/code/worktrees.ts';
import {
	countSessionCall,
	flushPrEventsOn,
	flushWatchNotificationsOn,
	sendToSession,
	sendUnheard
} from '#lib/stores/code/turnDriver.ts';

let onConstructedHook: (() => void) | null = null;

/** Register the PR-pending listener hook called when a `CodeSession` is created. */
export function setOnSessionConstructed(hook: () => void): void {
	onConstructedHook = hook;
}

/** The header fields a session saves as they change (`saveMeta`). */
type MetaField = 'backend' | 'effort' | 'helpers' | 'helperConfig' | 'mcpServers' | 'outsideFolder';

/** Change one header field now, and put it back if saving it fails. */
async function saveMeta<K extends MetaField>(
	session: CodeSession,
	key: K,
	value: CodeSession[K]
): Promise<void> {
	const prev = session[key];
	session[key] = value;
	try {
		await updateCodeSessionMeta(session.id, { [key]: value } as CodeSessionMetaPatch);
	} catch (e) {
		session[key] = prev;
		throw e;
	}
}

export class CodeSession implements CodeSessionView, CodeSessionHost {
	readonly id: string;
	readonly capabilities = isTauriRuntime() ? ALL_CAPABILITIES : BROWSER_CAPABILITIES;
	/** A browser reads its files through the computer it runs on. */
	readonly readFile: CodeSessionView['readFile'];
	readonly files: CodeSessionView['files'];
	root = $state('');
	wslDistro = $state<string | null>(null);
	readonly readOnly: boolean;
	remote = false;
	worktree = $state<string | null>(null);
	readonly forkedFrom: string | null;
	forkSource: string | null | undefined;
	folderMissing = $state(false);
	title = $state('');
	backend = $state<BackendOverride | null>(null);
	effort = $state<string | null>(null);
	helpers = $state<string[] | null>(null);
	helperConfig = $state<SessionHelperConfig | null>(null);
	mcpServers = $state<string[] | null>(null);
	outsideFolder = $state<boolean | null>(null);
	messages = $state<ChatMessage[]>([]);
	messageSteps = $state<Record<number, SearchStep[]>>({});
	subtaskNotices: SubtaskNotice[] = [];
	messageStats = $state<Record<number, MessageStats>>({});
	messageStops = $state<Record<number, AgentStopReason>>({});
	messageHistorySent = $state<Record<number, string[]>>({});
	compaction = $state.raw<CodeCompaction | null>(null);
	compacting = $state(false);
	rewinding = $state(false);
	status = $state<CodeSessionStatus>('idle');
	ticket = $state<InferenceTicket | null>(null);
	pauseCheckpoint = $state<CheckpointEvent | null>(null);
	readonly checkpointGate = new CheckpointGate((e) => {
		this.pauseCheckpoint = e;
	});
	spoken = false;
	aloud = false;
	unheard: SteeringMessage[] = [];
	coreTurnLive = false;
	coreTurn: string | null = null;
	runningTurn: string | null = null;
	followed = false;
	steering = $state<SteeringMessage[]>([]);
	steeringSent = $state.raw<SteeringMessage[]>([]);
	steeringDelivered = $state<DeliveredSteering[]>([]);
	returnedSteering = $state<string[]>([]);
	returnedImages = $state<string[]>([]);
	background = $state<BgProcess[]>([]);
	shellWait = $state.raw<ShellWait | null>(null);
	prefill = $state.raw<Prefill | null>(null);
	readonly live = new LiveTurn();
	searchSteps = $state<SearchStep[]>([]);
	lastError = $state<string | null>(null);
	saveError = $state<string | null>(null);
	contextNotice = $state<string | null>(null);
	usage = $state<{ promptTokens: number; completionTokens: number; contextSize: number } | null>(
		null
	);
	totals = $state<SessionUsage>(emptyUsage());
	agentsMd = $state<AgentsMd | null>(null);
	projectRoot = $state<string | null>(null);
	git = $state.raw<GitStatus | null>(null);
	readonly pr: SessionPr;
	readonly deploy = new SessionDeploy(this);
	fileNotes = $state<{ text: string; at: number }[]>([]);
	noticesSince: number;
	branchSeenByAgent: string | null | undefined = undefined;
	prEndTold: string | null = null;
	abortController: AbortController | null = null;
	turnGuard: TurnWriteGuard | null = null;
	private draftReader: (() => Prefill) | null = null;
	saving: Promise<void> = Promise.resolve();
	synced: SyncedThread;
	pendingCheckpoint: ChatMessage[] | null = null;
	turnDone: Promise<void> | null = null;
	cutCleanup: (() => void) | null = null;
	named = false;
	nameFrom: string | null = null;
	closed = false;
	flushing = false;
	noticesHeld = false;
	bgTimer: ReturnType<typeof setTimeout> | null = null;
	private readonly unwatch: () => void;
	private readonly unwatchShell: () => void;
	private readonly unwatchTasks: () => void;
	private readonly unfollowSubtasks: () => void;

	constructor(record: CodeSessionRecord) {
		this.pr = new SessionPr(record.id);
		void this.pr.load();
		onConstructedHook?.();
		this.id = record.id;
		({ readFile: this.readFile, files: this.files } = hostFiles(record.id));
		this.root = record.root;
		this.wslDistro = record.wsl_distro ?? null;
		this.readOnly = record.read_only ?? false;
		this.worktree = record.worktree ?? null;
		this.forkedFrom = record.forked_from ?? null;
		this.noticesSince = record.notices_seen_at ?? record.updated_at;
		this.branchSeenByAgent = decodeAgentBranch(record.agent_branch);
		this.title = isUnsetTitle(record.title) ? '' : record.title;
		this.backend = record.backend;
		this.effort = record.reasoning_effort;
		this.helpers = record.helpers;
		this.helperConfig = record.helperConfig;
		this.mcpServers = record.mcpServers;
		this.outsideFolder = record.outside_folder ?? null;
		const thread = decodeCodeSession(record.thread);
		this.synced = syncedFrom(record.updated_at, thread);
		if (thread) showThread(this, thread);
		this.unwatch = setCodeWatchCompletionHandler(this.id, () => {
			void this.flushWatchNotifications();
		});
		this.unwatchShell = setShellWaitListener(this.id, (wait) => this.onShellWait(wait));
		this.unwatchTasks = setTaskHandler(`code:${this.id}`, () => {
			void this.flushWatchNotifications();
		});
		this.unfollowSubtasks = followSessionSubtasks(this);
		if (thread) void settleOrphanSubtasks(this, record.updated_at);
		void initTasks()
			.then(() => this.flushWatchNotifications())
			.catch((e: unknown) => console.warn('code: could not deliver waiting notices:', e));
	}

	private onShellWait(wait: ShellWait | null): void {
		this.shellWait = wait;
		if (wait && this.status === 'running') this.status = 'waiting-shell';
		else if (!wait && this.status === 'waiting-shell') this.status = 'running';
	}

	removeSteering = (index: number): void => {
		this.steering = this.steering.filter((_, k) => k !== index);
	};

	ignoreProject = (): void => {
		this.projectRoot = null;
		this.agentsMd = null;
	};

	goToShell = (): void => {
		this.shellWait?.focus();
	};

	cancelShellWait = (): void => {
		this.shellWait?.cancel();
	};

	get streamingContent(): string {
		return this.live.streamingContent;
	}

	get roundText(): string {
		return this.live.roundText;
	}

	get pendingToolCalls(): PendingToolCall[] {
		return this.live.pendingToolCalls;
	}

	get busy(): boolean {
		return this.status !== 'idle' || this.rewinding;
	}

	send = (
		text: string,
		opts: { images?: string[]; skill?: SkillDoc; remote?: boolean } = {}
	): Promise<void> => sendToSession(this, text, opts).then(() => {});

	/**
	 * Send what was said aloud in a conversation. Resolves when its turn has
	 * ended, or, while one runs, when that one has the words. False when it
	 * couldn't be sent.
	 */
	say = (text: string, interrupts = false): Promise<boolean> =>
		sendToSession(this, text, { spoken: true, interrupts });

	sendUnheard = (): void => sendUnheard(this);

	followNext = (): boolean => followNext(this);

	continueTurn = (): Promise<void> => this.send(CONTINUE_PROMPT);

	canCompact = (): boolean => {
		const backend = this.backend ? ($state.snapshot(this.backend) as BackendOverride) : null;
		const contextSize = resolveBackendDescriptor(backend ?? undefined).contextSize;
		return chooseCut(this.messages, this.compaction?.at ?? 0, contextSize) !== null;
	};

	compactNow = (
		instructions = ''
	): Promise<'compacted' | 'nothing' | 'busy' | 'failed' | 'stopped'> =>
		compactSessionNow(this, instructions);

	stop = (): void => {
		this.checkpointGate.cancel();
		this.abortController?.abort();
		this.cutCleanup?.();
	};

	resolveCheckpoint = (decision: CheckpointDecision): void => {
		this.checkpointGate.resolve(decision);
	};

	stopBackground = (id: string): Promise<void> => stopSessionBackground(this, id);

	/**
	 * Stop the background subtasks still running, when the session closes,
	 * and save their cards as stopped: core's update comes once nothing here
	 * listens.
	 */
	stopBackgroundSubtasks = async (): Promise<void> => {
		const ids = activeBackgroundSubtasks(this);
		if (ids.length === 0) return;
		for (const id of ids) this.stopSubtask(id);
		const marked = markSubtasksStopped(this, ids, Date.now());
		this.searchSteps = marked.searchSteps;
		this.messageSteps = marked.messageSteps;
		await this.persist().catch((e: unknown) => {
			console.warn('[code] saving stopped subtask cards failed:', e);
		});
	};

	/** Stop one of this session's subtasks; its card turns to stopped when core ends it. */
	stopSubtask = (id: string): void => {
		void rpc.code_cancel_subtask({ subtaskId: id }).catch((e: unknown) => {
			console.warn('[code] stopping a subtask failed:', e);
		});
	};

	takeReturnedImages = (): string[] => {
		const images = this.returnedImages;
		this.returnedImages = [];
		return images;
	};

	setDraftReader = (read: () => Prefill): (() => void) => {
		this.draftReader = read;
		return () => {
			if (this.draftReader === read) this.draftReader = null;
		};
	};

	readDraft = (): Prefill | null => {
		const d = this.draftReader?.() ?? null;
		if (!d || (!d.text.trim() && d.images.length === 0)) return null;
		return { text: d.text, images: [...d.images] };
	};

	checkFolder = (): Promise<boolean> => checkSessionFolder(this);

	moveTo = (root: string, wslDistro: string | null = null): Promise<void> =>
		moveSessionTo(this, root, wslDistro);

	takeReturnedSteering = (): string[] => {
		const texts = this.returnedSteering;
		this.returnedSteering = [];
		return texts;
	};

	takePrefill = (): Prefill | null => {
		const p = this.prefill;
		this.prefill = null;
		return p;
	};

	addToDraft = (text: string): void => addToDraftOf(this, text);

	setBackend = (backend: BackendOverride | null) => saveMeta(this, 'backend', backend);
	setEffort = (effort: string | null) => saveMeta(this, 'effort', effort);
	setSessionHelpers = (ids: string[] | null) => saveMeta(this, 'helpers', ids);
	setSessionHelperConfig = (config: SessionHelperConfig | null) =>
		saveMeta(this, 'helperConfig', config);
	setSessionMcpServers = (ids: string[] | null) => saveMeta(this, 'mcpServers', ids);
	setOutsideFolder = (on: boolean | null) => saveMeta(this, 'outsideFolder', on);

	rename = async (title: string): Promise<void> => {
		const next = title.trim();
		if (!next || next === this.title) return;
		const prev = this.title;
		this.title = next;
		this.named = true;
		try {
			await updateCodeSessionMeta(this.id, { title: next });
		} catch (e) {
			this.title = prev;
			throw e;
		}
	};

	refreshGit = (): Promise<void> => refreshSessionGit(this);
	refreshBackground = (): Promise<void> => refreshSessionBackground(this);
	flushWatchNotifications = (): Promise<void> => flushWatchNotificationsOn(this);
	flushPrEvents = (): Promise<void> => flushPrEventsOn(this);

	snapshot = (): CodeSessionState => ({
		messages: $state.snapshot(this.messages) as ChatMessage[],
		messageSteps: $state.snapshot(this.messageSteps) as Record<number, SearchStep[]>,
		messageStats: $state.snapshot(this.messageStats),
		messageStops: $state.snapshot(this.messageStops),
		messageHistorySent: $state.snapshot(this.messageHistorySent),
		compaction: this.compaction,
		usage: $state.snapshot(this.totals)
	});

	snapshotPlain<T>(value: T): T {
		return $state.snapshot(value) as T;
	}

	planRewind = (index: number): Promise<{ at: number; files: RewindFile[] }> =>
		planSessionRewind(this, index);

	rewind = (
		index: number,
		opts: { restoreFiles: boolean; overwrite?: string[] }
	): Promise<RewindReport & { prefill: Prefill | null }> =>
		rewindSession(this, index, opts).finally(this.sendUnheard);

	dispose = async (): Promise<void> => {
		this.closed = true;
		// A turn another page sent goes on there.
		if (this.followed) this.abortController?.abort();
		else this.stop();
		this.unwatch();
		this.unwatchShell();
		this.unwatchTasks();
		this.unfollowSubtasks();
		this.pr.dispose();
		clearCodeWatches(this.id);
		resetSessionApproval(codeApprovalKey(this.id));
		if (this.bgTimer !== null) clearTimeout(this.bgTimer);
		this.bgTimer = null;
		await this.turnDone;
		await releaseFolder(this.id);
	};

	countCall(usage: Usage, subagent = false, ownModel = false): void {
		countSessionCall(this, usage, subagent, ownModel);
	}

	persist(): Promise<void> {
		// The page that sent the turn saves it.
		if (this.followed) return this.saving;
		return enqueueSessionSave(this, () => this.snapshot());
	}
}
