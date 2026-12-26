import { messageText, type ChatMessage, type Usage } from '#lib/api.ts';
import type { SkillDoc } from '#lib/ipc/gen/SkillDoc.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import type { SteeringMessage } from '#lib/agent/turnTypes.ts';
import { computeMessageStats } from '#lib/stores/chat.svelte.ts';
import { renderSlashMessage, typedText } from '#lib/skills/content.ts';
import {
	buildWatchNotification,
	consumeWatches,
	peekCompletedCodeWatches
} from '#lib/shell/backgroundWatch.ts';
import { buildSubtaskNotification } from '#lib/code/subtaskNotice.ts';
import { folderExists } from '#lib/code/db.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { attachCoreCodeTurn, runLiveCoreCodeTurn } from '#lib/stores/code/coreDriver.ts';
import { stepsToKeep, type CodeTurnResult } from '#lib/stores/code/coreOutcome.ts';
import { addSessionCall, catalogPrices } from '#lib/code/usageTotals.ts';
import { getOpenRouterCatalog } from '#lib/stores/openrouterCatalog.svelte.ts';
import { branchSeen } from '#lib/code/git.ts';
import { createWriteGuard, type TurnWriteGuard } from '#lib/code/folders.ts';
import { isSlashCommand, skillNamingText } from '#lib/code/sessionTitle.ts';
import { logDebug } from '#lib/debugLog.ts';
import { errMessage } from '#lib/utils/error.ts';
import {
	CLEANUP_WAIT_MS,
	imagesOf,
	userMessage,
	waitAtMost,
	type CodeSessionHost,
	type ToldState,
	type SessionSendOptions
} from '#lib/stores/code/types.ts';
import { giveBack, handBack, leaveSteering } from '#lib/stores/code/steering.ts';
import { catchUp } from '#lib/stores/code/sync.ts';
import { takeSessionAutoFix, takeSessionNotice } from '#lib/stores/code/worktrees.ts';
import { buildTurnCallbacks, type TurnTracking } from '#lib/stores/code/turnCallbacks.ts';

export function clearLive(host: CodeSessionHost): void {
	host.live.clear();
	host.searchSteps = [];
	host.steeringSent = [];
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
		paid: descriptor.kind === 'openrouter' || descriptor.kind === 'anthropic',
		prices: () => catalogPrices(getOpenRouterCatalog(), descriptor.modelId)
	};
	host.totals = addSessionCall(host.totals, usage, session, { subagent, ownModel });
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

/** Give `message` to the session's running turn, or null when none runs. */
function trySteerRunningCode(
	host: CodeSessionHost,
	message: SteeringMessage
): Promise<void> | null {
	if (host.pauseCheckpoint) {
		const { text, images } = message;
		host.checkpointGate.resolve({ action: 'continue', steering: { text, images } });
		return Promise.resolve();
	}
	return host.busy ? steerOrQueue(host, message) : null;
}

/**
 * Hand `message` to the turn core runs, or, while core has none (a turn not
 * yet admitted, `/compact`, a rewind), keep it: an admitted turn gets the
 * queue then, and a turn that ends, or never starts, hands it back.
 */
function steerOrQueue(host: CodeSessionHost, message: SteeringMessage): Promise<void> {
	if (host.coreTurnLive) return steerCore(host, message);
	host.steering = [...host.steering, message];
	return Promise.resolve();
}

/**
 * Send `message` into core's running turn. It shows as waiting until core
 * says the turn took it (`steeringTaken`); one core refuses is left (`leaveSteering`).
 */
function steerCore(host: CodeSessionHost, message: SteeringMessage): Promise<void> {
	const { text, images = [], interrupts } = message;
	host.steeringSent = [...host.steeringSent, message];
	const refused = () => {
		host.steeringSent = host.steeringSent.filter((m) => m !== message);
		leaveSteering(host, [message]);
		host.sendUnheard();
	};
	return rpc
		.code_steer_turn({
			sessionId: host.id,
			message: text,
			images: images.length ? images : null,
			...(interrupts ? { interrupts } : {})
		})
		.then((taken) => {
			// The turn ended first.
			if (!taken) refused();
		})
		.catch((e: unknown) => {
			logDebug('code', 'steering was not delivered', { id: host.id, error: errMessage(e) });
			refused();
		});
}

/** Core has taken the turn: from now on steering goes to it, the queue first. */
function coreTurnAdmitted(host: CodeSessionHost): void {
	host.coreTurnLive = true;
	const queued = host.steering;
	host.steering = [];
	for (const message of queued) void steerCore(host, message);
}

/** Send the words that no turn took (`leaveSteering`), unless one runs that they can wait for. */
export function sendUnheard(host: CodeSessionHost): void {
	if (host.busy || host.closed) return;
	const words = [...host.unheard, ...host.steering.filter((m) => m.spoken)].map((m) => m.text);
	if (words.length === 0) return;
	host.unheard = [];
	host.steering = host.steering.filter((m) => !m.spoken);
	void sendToSession(host, words.join('\n\n'), { spoken: true });
}

/** Open a turn with `message`, which names a session that has no name yet. */
async function startSentTurn(
	host: CodeSessionHost,
	{ text, images = [] }: SteeringMessage,
	aloud: boolean,
	skill?: SkillDoc
): Promise<boolean> {
	const body = skill ? renderSlashMessage(skill, text) : text;
	const namesFrom = resolveFirstTurnName(host, text, skill);
	// Core names the session when this turn ends (`code::session_title`),
	// and says so with `codeSessionRenamed`.
	if (namesFrom) host.named = true;
	host.nameFrom = namesFrom;
	const sent = await runSessionTurn(host, userMessage(body, images), { typed: true, aloud });
	// Unless what was said meanwhile has started the next turn.
	if (host.nameFrom === namesFrom) host.nameFrom = null;
	if (namesFrom && !sent) host.named = false;
	// One that the user stopped before it started was sent.
	return sent || !host.folderMissing;
}

/**
 * Send a message, or queue it as steering while a turn runs. False when it
 * couldn't be sent.
 */
export async function sendToSession(
	host: CodeSessionHost,
	text: string,
	opts: SessionSendOptions = {}
): Promise<boolean> {
	const trimmed = text.trim();
	const { images = [], spoken = false } = opts;
	if (host.closed || (!trimmed && images.length === 0)) return false;
	host.remote = opts.remote ?? false;
	host.spoken = spoken;
	const message: SteeringMessage = { text: trimmed, images };
	if (spoken) message.spoken = true;
	if (opts.interrupts) message.interrupts = true;
	const steered = trySteerRunningCode(host, message);
	if (steered) {
		await steered;
		return true;
	}
	if (host.folderMissing) {
		giveBack(host, trimmed, images);
		return false;
	}
	return startSentTurn(host, message, spoken, opts.skill);
}

/**
 * Deliver waiting watched commands and PR auto-fix events. A background
 * task's notice turn is core's (`host_tools::task_notices`), and arrives
 * like any turn core starts (`noticeTurnWatch.ts`).
 */
export async function flushWatchNotificationsOn(host: CodeSessionHost): Promise<void> {
	if (host.busy || host.closed || host.flushing || host.folderMissing || host.noticesHeld) return;
	if (host.subtaskNotices.length > 0) {
		const notices = host.subtaskNotices.splice(0);
		await runSessionTurn(host, { role: 'user', content: buildSubtaskNotification(notices) });
		return;
	}
	const completed = peekCompletedCodeWatches(host.id);
	if (completed.length === 0) {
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
	if (host.busy) {
		void steerOrQueue(host, { text: content, images: [] });
		await host.turnDone;
	} else await runSessionTurn(host, { role: 'user', content }, { autoFix: true });
	// A turn the user stopped is theirs to go on with.
	if (!host.noticesHeld) await host.pr.fixEnded();
}

/**
 * Run a turn opening with `opening`, or follow core's turn `attach` that
 * opened with it. Resolves to whether the turn ran.
 */
export function runSessionTurn(
	host: CodeSessionHost,
	opening: ChatMessage,
	opts: { typed?: boolean; aloud?: boolean; autoFix?: boolean; attach?: string } = {}
): Promise<boolean> {
	if (host.busy || host.closed) return Promise.resolve(false);
	if (opts.typed) host.noticesHeld = false;
	host.aloud = opts.aloud ?? false;
	host.status = 'running';
	const done = executeSessionTurn(
		host,
		opening,
		opts.typed ?? false,
		opts.autoFix ?? false,
		opts.attach ?? null
	).finally(() => {
		host.status = 'idle';
		host.shellWait = null;
		host.turnDone = null;
		void host.checkFolder();
		host.sendUnheard();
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
	autoFix: boolean,
	attach: string | null
): Promise<boolean> {
	host.lastError = null;
	host.contextNotice = null;
	clearLive(host);
	host.messages = [...host.messages, opening];

	const abort = new AbortController();
	host.abortController = abort;
	// Core's own turn is in the stored thread already: its save sorts that out.
	if (!attach) await catchUp(host, opening);
	const openingAt = host.messages.length - 1;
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
		const callbacks = buildTurnCallbacks(host, tracking, () => coreTurnAdmitted(host), autoFix);
		// Core's own turn has its opening already: what the session has to
		// tell the model waits for the next turn.
		const result = attach
			? await attachCoreCodeTurn(host, abort.signal, attach, callbacks, tracking)
			: await runLiveCoreCodeTurn(
					host,
					abort.signal,
					await takeSessionNotice(host),
					callbacks,
					tracking
				);
		// What is sent from here on is kept, and handed back below.
		host.coreTurnLive = false;
		if (typed && result.outcome === 'aborted' && !tracking.admitted) started = false;
		else commitTurnResult(host, result, tracking.lastCallStats, startedAt);
	} catch (e) {
		host.lastError = errMessage(e);
		logDebug('code', 'turn threw', { id: host.id, error: host.lastError });
	} finally {
		host.coreTurnLive = false;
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
	const queued = [...host.unheard, ...host.steering];
	host.unheard = [];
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
	const kept = stepsToKeep(result, host.searchSteps, answerIndex, host.messages.length - 1);
	if (kept) host.messageSteps = { ...host.messageSteps, [kept.at]: kept.steps };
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
	// Core hands back what it was sent and never took, without who said it.
	const said = host.steeringSent.filter((m) => m.spoken).map((m) => m.text);
	const undelivered = result.undeliveredSteering.map((m): SteeringMessage =>
		said.includes(m.text) ? { ...m, spoken: true } : m
	);
	leaveSteering(host, [...undelivered, ...host.steering], result.outcome === 'aborted');
	host.steering = [];
	host.steeringSent = [];
}
