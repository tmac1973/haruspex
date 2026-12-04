import { messageText, type BackendOverride, type ChatMessage, type Usage } from '#lib/api.ts';
import type { SkillDoc } from '#lib/ipc/gen/SkillDoc.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import type { SteeringMessage } from '#lib/agent/loop.ts';
import { markStepsStopped } from '#lib/agent/steps.ts';
import { buildSubtaskNotification } from '#lib/code/backgroundSubtasks.ts';
import { computeMessageStats } from '#lib/stores/chat.svelte.ts';
import { renderSlashMessage, typedText } from '#lib/skills/content.ts';
import {
	buildWatchNotification,
	consumeWatches,
	peekCompletedCodeWatches
} from '#lib/shell/backgroundWatch.ts';
import { takeNotices } from '#lib/tasks/notices.ts';
import { hasPendingNotices } from '#lib/tasks/store.svelte.ts';
import { folderExists, updateCodeSessionMeta, type SessionHelperConfig } from '#lib/code/db.ts';
import { isCoreCutoverActive } from '#lib/ipc/coreCutover.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { coreRunsCodeSession, runLiveCoreCodeTurn } from '#lib/stores/code/coreDriver.ts';
import { runCodeTurn, type CodeTurnResult } from '#lib/code/runCodeTurn.ts';
import { addSessionCall, catalogPrices } from '#lib/code/usageTotals.ts';
import { getOpenRouterCatalog } from '#lib/stores/openrouterCatalog.svelte.ts';
import { branchSeen } from '#lib/code/git.ts';
import { createWriteGuard, type TurnWriteGuard } from '#lib/code/folders.ts';
import { isSlashCommand, nameSession, skillNamingText } from '#lib/code/sessionTitle.ts';
import { logDebug } from '#lib/debugLog.ts';
import { errMessage } from '#lib/utils/error.ts';
import {
	CLEANUP_WAIT_MS,
	imagesOf,
	userMessage,
	waitAtMost,
	type CodeSessionHost,
	type ToldState
} from '#lib/stores/code/types.ts';
import {
	resolveWorktreeSource,
	takeSessionAutoFix,
	takeSessionNotice
} from '#lib/stores/code/worktrees.ts';
import { buildTurnCallbacks, type TurnTracking } from '#lib/stores/code/turnCallbacks.ts';

export function giveBack(host: CodeSessionHost, text: string, images: string[]): void {
	if (text) host.returnedSteering = [...host.returnedSteering, text];
	if (images.length) host.returnedImages = [...host.returnedImages, ...images];
}

export function handBack(host: CodeSessionHost, steers: SteeringMessage[]): void {
	for (const m of steers) giveBack(host, m.text, m.images ?? []);
}

export function clearLive(host: CodeSessionHost): void {
	host.live.clear();
	host.searchSteps = [];
	host.steeringDelivered = [];
}

/** Add one model call of the session's agent or sub-agent to `totals`. */
export function countSessionCall(
	host: CodeSessionHost,
	usage: Usage,
	subagent = false,
	ownModel = false
): void {
	const descriptor = resolveBackendDescriptor(host.backend ?? undefined);
	const session = {
		openrouter: descriptor.kind === 'openrouter',
		prices: () => catalogPrices(getOpenRouterCatalog(), descriptor.modelId)
	};
	host.totals = addSessionCall(host.totals, usage, session, { subagent, ownModel });
}

/** Name the session from its first message once its first turn completes. */
export async function nameSessionFromFirstMessage(
	host: CodeSessionHost,
	message: string
): Promise<void> {
	const backend = host.backend ? (host.snapshotPlain(host.backend) as BackendOverride) : null;
	const title = await nameSession(message, backend);
	if (host.title || !title) return;
	try {
		await updateCodeSessionMeta(host.id, { title });
		if (!host.title) host.title = title;
	} catch (e) {
		logDebug('code', 'saving the title failed', { id: host.id, error: errMessage(e) });
	}
}

function resolveFirstTurnName(
	host: CodeSessionHost,
	trimmed: string,
	skill?: SkillDoc
): string | null {
	if (host.named || host.title) return null;
	if (skill) return skillNamingText(skill.name, trimmed);
	return trimmed && !isSlashCommand(trimmed) ? trimmed : null;
}

/** Whether the session's turns run in `haruspex-core` rather than the TypeScript loop. */
function runsInCore(host: CodeSessionHost): boolean {
	return isCoreCutoverActive() && coreRunsCodeSession(host);
}

function trySteerRunningCode(host: CodeSessionHost, text: string, images: string[]): boolean {
	if (host.pauseCheckpoint) {
		host.checkpointGate.resolve({ action: 'continue', steering: { text, images } });
		return true;
	}
	if (!host.busy) return false;
	if (runsInCore(host)) {
		void rpc
			.code_steer_turn({ sessionId: host.id, message: text, images: images.length ? images : null })
			.then((taken) => {
				// The turn ended first: hand the message back to the composer.
				if (!taken) giveBack(host, text, images);
			})
			.catch((e: unknown) => {
				logDebug('code', 'steering was not delivered', { id: host.id, error: errMessage(e) });
				giveBack(host, text, images);
			});
	} else {
		host.steering = [...host.steering, { text, images }];
	}
	return true;
}

/** Send a message or queue it as steering while a turn runs. */
export async function sendToSession(
	host: CodeSessionHost,
	text: string,
	opts: { images?: string[]; skill?: SkillDoc; remote?: boolean } = {}
): Promise<void> {
	const trimmed = text.trim();
	const images = opts.images ?? [];
	if (host.closed || (!trimmed && images.length === 0)) return;
	host.remote = opts.remote ?? false;
	if (trySteerRunningCode(host, trimmed, images)) return;
	if (host.folderMissing) {
		giveBack(host, trimmed, images);
		return;
	}
	const body = opts.skill ? renderSlashMessage(opts.skill, trimmed) : trimmed;
	const namesFrom = resolveFirstTurnName(host, trimmed, opts.skill);
	if (namesFrom) host.named = true;
	const sent = await runSessionTurn(host, userMessage(body, images), { typed: true });
	if (namesFrom && sent) await nameSessionFromFirstMessage(host, namesFrom);
	else if (namesFrom) host.named = false;
}

/** Deliver waiting watched commands, background tasks, subtasks, and PR auto-fix events. */
export async function flushWatchNotificationsOn(host: CodeSessionHost): Promise<void> {
	if (host.busy || host.closed || host.flushing || host.folderMissing || host.noticesHeld) return;
	const completed = peekCompletedCodeWatches(host.id);
	if (completed.length === 0) {
		if (await flushTaskNoticesOn(host)) return;
		if (await flushSubtaskNotificationsOn(host)) return;
		await flushPrEventsOn(host);
		return;
	}
	host.flushing = true;
	let body: string;
	try {
		body = await buildWatchNotification(completed);
	} finally {
		host.flushing = false;
	}
	if (host.busy || host.closed) return;
	consumeWatches(completed.map((w) => w.id));
	await runSessionTurn(host, { role: 'user', content: body });
}

async function flushTaskNoticesOn(host: CodeSessionHost): Promise<boolean> {
	const owner = `code:${host.id}`;
	if (!hasPendingNotices(owner)) return false;
	host.flushing = true;
	let notice: { text: string; images: string[] };
	try {
		notice = await takeNotices(owner);
	} finally {
		host.flushing = false;
	}
	if (!notice.text) return false;
	if (host.busy) host.steering = [...host.steering, notice];
	else await runSessionTurn(host, userMessage(notice.text, notice.images));
	return true;
}

async function flushSubtaskNotificationsOn(host: CodeSessionHost): Promise<boolean> {
	if (host.busy || host.closed || host.completedSubtasks.length === 0) return false;
	const done = host.completedSubtasks;
	host.completedSubtasks = [];
	await runSessionTurn(host, { role: 'user', content: buildSubtaskNotification(done) });
	return true;
}

/** Auto-fix (#1391): hand pending PR events to a turn once idle. */
export async function flushPrEventsOn(host: CodeSessionHost): Promise<void> {
	if (host.busy || host.closed || host.flushing || host.folderMissing || host.noticesHeld) return;
	await host.pr.loaded;
	const row = host.pr.row;
	if (!row?.auto_fix || row.pending.length === 0 || host.flushing) return;
	host.flushing = true;
	let content: string | null = null;
	try {
		content = await takeSessionAutoFix(host, row);
	} catch (e) {
		logDebug('code', 'Auto-fix could not take its events', { id: host.id, error: errMessage(e) });
	} finally {
		host.flushing = false;
	}
	if (!content) return;
	if (host.busy) host.steering = [...host.steering, { text: content, images: [] }];
	else await runSessionTurn(host, { role: 'user', content }, { autoFix: true });
}

/** Run a turn opening with `opening`. Resolves to whether the turn ran. */
export function runSessionTurn(
	host: CodeSessionHost,
	opening: ChatMessage,
	opts: { typed?: boolean; autoFix?: boolean } = {}
): Promise<boolean> {
	if (host.busy || host.closed) return Promise.resolve(false);
	if (opts.typed) host.noticesHeld = false;
	host.status = 'running';
	const done = executeSessionTurn(
		host,
		opening,
		opts.typed ?? false,
		opts.autoFix ?? false
	).finally(() => {
		host.status = 'idle';
		host.shellWait = null;
		host.turnDone = null;
		void host.checkFolder();
		queueMicrotask(() => void host.flushWatchNotifications());
	});
	host.turnDone = done.then(() => {});
	return done;
}

async function cleanupAfterTurn(
	host: CodeSessionHost,
	guard: TurnWriteGuard,
	started: boolean,
	pushed: boolean,
	opening: ChatMessage,
	typed: boolean,
	told: ToldState
): Promise<void> {
	host.checkpointGate.cancel();
	host.pendingCheckpoint = null;
	host.abortController = null;
	clearLive(host);
	host.ticket = null;
	host.turnGuard = null;
	const cut = new Promise<void>((resolve) => (host.cutCleanup = resolve));
	const step = async (name: string, work: Promise<unknown>) => {
		const done = await waitAtMost(work, CLEANUP_WAIT_MS, cut);
		if (!done) logDebug('code', 'turn cleanup gave up waiting', { id: host.id, step: name });
		return done;
	};
	await step('release folder', guard.finish());
	if (started) {
		await step('git status', host.refreshGit());
		host.branchSeenByAgent = branchSeen(host.git);
		void host.pr.afterTurn(host.git, pushed);
		if (!(await step('save', host.persist()))) {
			host.saveError = 'The session has not saved yet.';
			host.saving = Promise.resolve();
		}
	} else {
		unsendTurn(host, opening, typed, told);
	}
	host.cutCleanup = null;
	void host.refreshBackground();
}

async function executeSessionTurn(
	host: CodeSessionHost,
	opening: ChatMessage,
	typed: boolean,
	autoFix = false
): Promise<boolean> {
	host.lastError = null;
	host.contextNotice = null;
	clearLive(host);
	host.returnedSteering = [];
	host.returnedImages = [];
	const openingAt = host.messages.length;
	host.messages = [...host.messages, opening];

	const abort = new AbortController();
	host.abortController = abort;
	const startedAt = Date.now();
	const guard = createWriteGuard({
		sessionId: host.id,
		root: host.root,
		wslDistro: host.wslDistro,
		title: () => host.title,
		checkpointAt: openingAt
	});
	host.turnGuard = guard;
	const told: ToldState = {
		openingAt,
		since: host.noticesSince,
		branch: host.branchSeenByAgent,
		notes: host.fileNotes
	};
	const tracking: TurnTracking = {
		admitted: false,
		pushed: false,
		toldWaiting: false,
		lastCallStats: null
	};
	let started = true;

	try {
		if (!(await folderExists(host.root, host.wslDistro))) {
			host.folderMissing = true;
			started = false;
			return false;
		}
		const notice = await takeSessionNotice(host);
		if (runsInCore(host)) return (await runLiveCoreCodeTurn(host, abort.signal, notice), true);
		const result = await runCodeTurn({
			sessionId: host.id,
			root: host.root,
			title: () => host.title,
			thread: host.snapshotPlain(host.messages),
			compaction: host.compaction,
			lastUsage: host.usage,
			backend: host.backend ? (host.snapshotPlain(host.backend) as BackendOverride) : null,
			effort: host.effort,
			helpers: host.helpers ? [...host.helpers] : null,
			helperConfig: host.helperConfig
				? (host.snapshotPlain(host.helperConfig) as SessionHelperConfig)
				: null,
			mcpServers: host.mcpServers ? [...host.mcpServers] : null,
			readOnly: host.readOnly,
			remote: host.remote,
			wslDistro: host.wslDistro,
			writeGuard: guard,
			worktree: host.worktree
				? { branch: host.git?.branch ?? null, source: await resolveWorktreeSource(host) }
				: undefined,
			notice,
			signal: abort.signal,
			...buildTurnCallbacks(host, abort, autoFix, tracking)
		});
		if (typed && result.outcome === 'aborted' && !tracking.admitted) started = false;
		else commitTurnResult(host, result, tracking.lastCallStats, startedAt);
	} catch (e) {
		host.lastError = errMessage(e);
		logDebug('code', 'turn threw', { id: host.id, error: host.lastError });
	} finally {
		await cleanupAfterTurn(host, guard, started, tracking.pushed, opening, typed, told);
	}
	return started;
}

function unsendTurn(
	host: CodeSessionHost,
	opening: ChatMessage,
	typed: boolean,
	told: ToldState
): void {
	host.messages = host.messages.slice(0, told.openingAt);
	host.noticesSince = told.since;
	host.branchSeenByAgent = told.branch;
	host.fileNotes = told.notes;
	host.lastError = null;
	const queued = host.steering;
	host.steering = [];
	if (!typed) {
		handBack(host, queued);
		return;
	}
	const text = typedText(messageText(opening.content)).trim();
	giveBack(host, [text, ...queued.map((m) => m.text)].filter(Boolean).join('\n\n'), [
		...imagesOf(opening),
		...queued.flatMap((m) => m.images ?? [])
	]);
}

function keepSteps(host: CodeSessionHost, result: CodeTurnResult, answerIndex: number): void {
	const stopped = result.outcome === 'aborted';
	const at = answerIndex >= 0 ? answerIndex : stopped ? host.messages.length - 1 : -1;
	if (at < 0 || result.added.length === 0 || host.searchSteps.length === 0) return;
	const steps = stopped ? markStepsStopped(host.searchSteps) : host.searchSteps;
	host.messageSteps = { ...host.messageSteps, [at]: steps };
}

function commitTurnResult(
	host: CodeSessionHost,
	result: CodeTurnResult,
	lastCallStats: { durationMs: number; completionTokens: number } | null,
	startedAt: number
): void {
	const start = host.messages.length;
	host.messages = [...host.messages, ...result.added];
	const last = result.added[result.added.length - 1];
	const answerIndex =
		last && last.role === 'assistant' && !last.tool_calls ? start + result.added.length - 1 : -1;
	keepSteps(host, result, answerIndex);
	if (answerIndex >= 0) {
		const stats =
			result.outcome === 'complete'
				? computeMessageStats(lastCallStats, Date.now() - startedAt)
				: null;
		if (stats) host.messageStats = { ...host.messageStats, [answerIndex]: stats };
		if (result.outcome === 'complete' && result.stopReason !== 'complete') {
			host.messageStops = { ...host.messageStops, [answerIndex]: result.stopReason };
		}
	}
	if (result.outcome === 'aborted') host.lastError = 'Stopped.';
	if (
		result.outcome === 'aborted' ||
		(result.outcome === 'complete' && result.stopReason !== 'complete')
	) {
		host.noticesHeld = true;
	}
	if (result.outcome === 'error') {
		host.lastError = result.error ?? 'The turn failed.';
		logDebug('code', 'turn failed', { id: host.id, error: host.lastError });
	}
	handBack(host, [...result.undeliveredSteering, ...host.steering]);
	host.steering = [];
}
