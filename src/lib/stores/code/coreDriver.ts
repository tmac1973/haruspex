/**
 * A Code tab turn in `haruspex-core`: what the session sends (its message,
 * its earlier thread, what this window decides for the turn) and how the
 * streamed result lands back in the session.
 */

import { rpc } from '#lib/ipc/rpc.ts';
import { registerSessionCheckpointHandler } from '#lib/agent/checkpointGate.ts';
import {
	messageText,
	unansweredNotice,
	withNotice,
	type BackendOverride,
	type ChatMessage,
	type ToolDefinition,
	type Usage
} from '#lib/api.ts';
import { modelThread } from '#lib/code/compaction.ts';
import { touchesPr } from '#lib/code/pr.svelte.ts';
import type { CodeTurnResult } from '#lib/stores/code/coreOutcome.ts';
import { logDebug } from '#lib/debugLog.ts';
import type { CodeSendTurnRequest } from '#lib/ipc/gen/CodeSendTurnRequest.ts';
import type { CodeTurnOutcome } from '#lib/ipc/gen/CodeTurnOutcome.ts';
import type { SessionHelperConfig } from '#lib/code/db.ts';
import { startHostedTurn, type HostedTurn } from '#lib/delegates/hostedTools.ts';
import { helperPrompts, sessionHelpers } from '#lib/helpers/registry.ts';
import {
	applyCoreToolStep,
	awaitCoreTurn,
	CORE_STEP_PROGRESS,
	type CoreToolStepUpdate,
	type CoreUsageUpdate
} from '#lib/stores/chat/coreDriver.ts';
import {
	callArguments,
	checkpointMessages,
	fileDiffOf,
	turnResultFromOutcome,
	type CoreTurnEnding
} from '#lib/stores/code/coreOutcome.ts';
import { roundPlacer } from '#lib/stores/code/coreRounds.ts';
import { addSubtaskCost, applySessionSubtaskEvent } from '#lib/stores/code/coreSubtasks.ts';
import { registerCoreEventListener } from '#lib/stores/coreEventBridge.svelte.ts';
import { compactBeforeCoreTurn, type CompactionHooks } from '#lib/stores/code/coreCompaction.ts';
import { BG_TOOLS, imagesOf, type CodeSessionHost } from '#lib/stores/code/types.ts';
import { toTurnHistory } from '#lib/stores/coreHistory.ts';
import { getSettings, turnReasoning } from '#lib/stores/settings.ts';
import { resolveBackendDescriptor, type BackendDescriptor } from '#lib/inference/descriptor.ts';
import { shellProject } from '#lib/skills/project.ts';
import { ioRoot } from '#lib/code/paths.ts';
import { sleep } from '#lib/utils/async.ts';
import { errMessage } from '#lib/utils/error.ts';

/**
 * Keep a session's subtask cards in step with core for as long as it is
 * open here: each card's head, its own steps, and its model calls in the
 * session's totals. A background subtask outlives its turn, so its card may
 * be on a saved message; its result waits in `subtaskNotices` for a turn.
 */
export function followSessionSubtasks(host: CodeSessionHost): () => void {
	return registerCoreEventListener((event) => {
		const effect = applySessionSubtaskEvent(host, host.id, event);
		if (!effect) return;
		if (effect.searchSteps) host.searchSteps = effect.searchSteps;
		if (effect.messageSteps) host.messageSteps = effect.messageSteps;
		if (effect.usage && effect.session) {
			// Priced as the session prices it, so the card and the header agree;
			// a subtask on a model of its own brings its own cost.
			const before = host.totals.costUsd;
			host.countCall(effect.usage, true, effect.ownModel === true);
			const after = host.totals.costUsd;
			if (after !== null) addCost(host, effect.session, after - (before ?? 0));
		}
		// A saved message changed: keep it, as a turn's end would.
		if (effect.messageSteps && !host.busy) void host.persist().catch(() => {});
		if (effect.notice) {
			host.subtaskNotices.push(effect.notice);
			void host.flushWatchNotifications();
		}
	});
}

/** `usd` more on the card of the subtask running as `session`, wherever it is. */
function addCost(host: CodeSessionHost, session: string, usd: number): void {
	const live = addSubtaskCost(host.searchSteps, session, usd);
	if (live !== host.searchSteps) {
		host.searchSteps = live;
		return;
	}
	for (const [key, steps] of Object.entries(host.messageSteps)) {
		const saved = addSubtaskCost(steps, session, usd);
		if (saved !== steps) {
			host.messageSteps = { ...host.messageSteps, [key]: saved };
			return;
		}
	}
}

/** The TOOLS lines of the session's helpers whose tools this turn is offered. */
function hostedHelperLines(host: CodeSessionHost, hosted: HostedTurn): string {
	const offered = new Set(
		(hosted.desktop?.hostedTools as ToolDefinition[] | undefined)?.map((t) => t.function.name)
	);
	const defs = sessionHelpers(host.helpers).filter((h) => h.tools.some((t) => offered.has(t)));
	return helperPrompts(defs, host.readOnly, host.helperConfig)
		.flatMap((h) => (h.prompt ? [h.prompt] : []))
		.join('\n');
}

/** What this window decides for the session's turn, and its hosted tools' context. */
function hostCodeTurn(
	host: CodeSessionHost,
	thread: ChatMessage[],
	backend: BackendOverride | null,
	vision: boolean,
	images: string[],
	onApprovalWait?: (waiting: boolean) => void
): HostedTurn {
	const helperConfig = host.helperConfig
		? (host.snapshotPlain(host.helperConfig) as SessionHelperConfig)
		: null;
	const session = {
		codeReadOnly: host.readOnly,
		codeRemote: host.remote,
		codeSessionId: host.id,
		codeHelperConfig: helperConfig,
		codeMcpServers: host.mcpServers ? [...host.mcpServers] : null,
		// A window-hosted tool reaches a WSL session's folder through its distro.
		wslDistro: host.wslDistro
	};
	return startHostedTurn(
		host.id,
		{
			...session,
			messages: thread,
			workingDir: host.root,
			codeMode: true,
			shellMode: false,
			codeHelpers: host.helpers ? [...host.helpers] : null,
			visionSupported: vision,
			interactive: true,
			backend: backend ?? undefined
		},
		{
			...session,
			workingDir: host.root,
			codeMode: true,
			shellMode: false,
			codeWriteGuard: host.turnGuard ?? undefined,
			codeAutoApprove: getSettings().codeAutoApprove,
			codeEffort: host.effort,
			requester: () => host.title,
			interactive: true,
			visionSupported: vision,
			userImages: images,
			backend,
			deepResearch: false,
			filesWrittenThisTurn: new Set(),
			filesRewritableThisTurn: new Set(),
			onApprovalWait
		}
	);
}

/** What the session does with a core turn as it runs (`buildTurnCallbacks`). */
export interface CoreCodeTurnHooks extends CompactionHooks {
	onAdmitted: () => void;
	/** A prompt for this turn waits on the user (true), or was answered (false). */
	onApprovalWait?: (waiting: boolean) => void;
	onCheckpoint: (added: ChatMessage[]) => void;
	onUsage: (usage: Usage, contextSize: number) => void;
	onCallStats: (stats: { durationMs: number; completionTokens: number }) => void;
}

/** How long to wait for core to mark a turn finished after its last event. */
const OUTCOME_WAIT_MS = 2000;

function readOutcome(sessionId: string): Promise<CodeTurnOutcome | null> {
	return rpc.code_turn_outcome({ sessionId }).catch((e: unknown) => {
		logDebug('code', 'reading the turn from core failed', { id: sessionId, error: errMessage(e) });
		return null;
	});
}

/** The turn's outcome once core has marked it finished, or the last one read. */
async function finishedOutcome(
	sessionId: string,
	turnId: string | null
): Promise<CodeTurnOutcome | null> {
	const deadline = Date.now() + OUTCOME_WAIT_MS;
	for (;;) {
		const outcome = await readOutcome(sessionId);
		// Another turn's record is not this turn's.
		if (outcome && turnId && outcome.turnId !== turnId) return null;
		if (!outcome || outcome.finished || Date.now() >= deadline) return outcome;
		await sleep(25);
	}
}

/**
 * After each step core finishes: save what the turn has done so far, give
 * the step its arguments and its diff card, and note what it touched.
 */
function stepSync(host: CodeSessionHost, hooks: CoreCodeTurnHooks, tracking: { pushed: boolean }) {
	let diffsGiven = 0;
	let chain: Promise<void> = Promise.resolve();
	const sync = async (step: CoreToolStepUpdate) => {
		const outcome = await readOutcome(host.id);
		if (!outcome) return;
		const args = callArguments(outcome, step.stepId);
		// Tools that write run one at a time, so the changes that have
		// appeared since the last step are this step's.
		const changes = outcome.fileChanges.slice(diffsGiven);
		diffsGiven = outcome.fileChanges.length;
		const fileDiff = changes.map((c) => fileDiffOf(c, step.toolName)).find((d) => d !== null);
		host.searchSteps = host.searchSteps.map((s) =>
			s.id === step.stepId
				? { ...s, ...(args ? { args } : {}), ...(fileDiff ? { fileDiff } : {}) }
				: s
		);
		if (BG_TOOLS.has(step.toolName)) void host.refreshBackground();
		if (args && touchesPr(step.toolName, args)) tracking.pushed = true;
		hooks.onCheckpoint(checkpointMessages(outcome));
	};
	return {
		/** A step ended. Steps are synced in the order they ended. */
		stepEnded(step: CoreToolStepUpdate): void {
			chain = chain.then(() => sync(step));
		},
		/** Every sync started so far has finished. */
		settled: (): Promise<void> => chain
	};
}

/**
 * Core's usage reports, given to the session as a turn in this window gives
 * them. Core reports once per model call, so the time since the last report
 * is that call's.
 */
function usageReporter(hooks: CoreCodeTurnHooks, contextSize: number) {
	let callStartedAt = Date.now();
	return (u: CoreUsageUpdate): void => {
		hooks.onUsage(
			{
				prompt_tokens: u.promptTokens,
				completion_tokens: u.completionTokens,
				total_tokens: u.totalTokens,
				...(u.cost !== undefined ? { cost: u.cost } : {})
			},
			contextSize
		);
		const now = Date.now();
		hooks.onCallStats({ durationMs: now - callStartedAt, completionTokens: u.completionTokens });
		callStartedAt = now;
	};
}

/**
 * What core is sent for the turn. `checkpointAt` is the opening message's
 * place in the thread: the turn's files are saved under it, for Rewind.
 */
function codeTurnRequest(
	host: CodeSessionHost,
	descriptor: BackendDescriptor,
	opening: ChatMessage | undefined,
	images: string[],
	earlier: ChatMessage[],
	instructions: string,
	checkpointAt: number
): CodeSendTurnRequest {
	const s = getSettings();
	const reasoning = turnReasoning(descriptor);
	return {
		sessionId: host.id,
		repoRoot: host.root,
		content: opening ? messageText(opening.content) : '',
		images: images.length > 0 ? images : null,
		// The session's own effort, then the model's choice, then Model defaults.
		thinkingEnabled: reasoning.thinking,
		reasoningEffort: host.effort ?? reasoning.effort,
		history: toTurnHistory(earlier),
		readOnly: host.readOnly,
		customInstructions: instructions || null,
		maxIterations: s.codeMaxIterationsEnabled ? s.codeMaxIterations : null,
		title: host.title,
		checkpointAt,
		nameFrom: host.nameFrom
	};
}

/**
 * Run one Code turn in `haruspex-core`, and return it as a turn run in this
 * window is returned, for the session to commit the same way. `notice` is
 * what the session has to tell the model before its message (files changed
 * under it, a new branch).
 */
export async function runLiveCoreCodeTurn(
	host: CodeSessionHost,
	signal: AbortSignal,
	notice: string | null,
	hooks: CoreCodeTurnHooks,
	tracking: { pushed: boolean }
): Promise<CodeTurnResult> {
	// Ask the user to trust any repo AGENTS.md / project skills before starting the turn.
	// A WSL session's repo is read through its distro's share.
	await shellProject(ioRoot(host.root, host.wslDistro)).catch((e: unknown) => {
		console.warn('code: could not check whether the project is trusted:', errMessage(e));
	});
	if (signal.aborted) return turnResultFromOutcome(null, '', { how: 'aborted' });

	const stored = host.snapshotPlain(host.messages) as ChatMessage[];
	const notes = [unansweredNotice(stored), notice].filter((n): n is string => !!n).join('\n\n');
	const thread = notes ? withNotice(stored, notes) : stored;
	const opening = thread.at(-1);
	const s = getSettings();
	const backend = host.backend ? (host.snapshotPlain(host.backend) as BackendOverride) : null;
	const descriptor = resolveBackendDescriptor(backend ?? undefined);
	// Rejects only when the turn was stopped while its older turns were summarised.
	const compaction = await compactBeforeCoreTurn(host, thread, backend, descriptor, signal, hooks)
		.then((c) => ({ c }))
		.catch(() => null);
	if (!compaction) return turnResultFromOutcome(null, '', { how: 'aborted' });
	const earlier = modelThread({ messages: thread, compaction: compaction.c }).slice(0, -1);
	const images = opening ? imagesOf(opening) : [];
	const hosted = hostCodeTurn(
		host,
		thread,
		backend,
		descriptor.vision,
		images,
		hooks.onApprovalWait
	);
	const instructions = [s.codeCustomSystemPrompt?.trim(), hostedHelperLines(host, hosted)]
		.filter(Boolean)
		.join('\n\n');
	try {
		return await followCoreTurn(host, signal, hooks, tracking, descriptor.contextSize, async () => {
			const ack = await rpc.code_send_turn({
				req: codeTurnRequest(
					host,
					descriptor,
					opening,
					images,
					earlier,
					instructions,
					stored.length - 1
				),
				desktop: hosted.desktop
			});
			return ack.turnId;
		});
	} finally {
		hosted.end();
	}
}

/**
 * Follow a Code turn core started with no page asking (on the server, the
 * one that tells the session a watched background command has ended,
 * `noticeTurnWatch.ts`) as this window follows its own: its text as it
 * streams, its steps, steering and Stop, and its questions and approvals
 * (core asks this page only while it follows, `code::notice_prompts`). Returned as a turn run here is, for
 * the session to commit and save the same way.
 */
export async function attachCoreCodeTurn(
	host: CodeSessionHost,
	signal: AbortSignal,
	turnId: string,
	hooks: CoreCodeTurnHooks,
	tracking: { pushed: boolean }
): Promise<CodeTurnResult> {
	const backend = host.backend ? (host.snapshotPlain(host.backend) as BackendOverride) : null;
	const { contextSize } = resolveBackendDescriptor(backend ?? undefined);
	// While this page follows the turn, its questions come here.
	const follow = (following: boolean) =>
		rpc.code_notice_follow({ sessionId: host.id, turnId, following }).catch((e: unknown) => {
			logDebug('code', 'following the turn failed', { id: host.id, error: errMessage(e) });
		});
	await follow(true);
	try {
		return await followCoreTurn(host, signal, hooks, tracking, contextSize, () =>
			Promise.resolve(turnId)
		);
	} finally {
		void follow(false);
	}
}

/** Core's turn took the next `count` messages it was sent, after the steps so far. */
export function steeringTaken(host: CodeSessionHost, count: number): void {
	const taken = host.steeringSent.slice(0, count);
	if (taken.length === 0) return;
	host.steeringSent = host.steeringSent.slice(taken.length);
	const at = host.searchSteps.length;
	host.steeringDelivered = [...host.steeringDelivered, ...taken.map((steer) => ({ steer, at }))];
}

/** Follow the turn `startTurn` starts (or names) until it ends. */
async function followCoreTurn(
	host: CodeSessionHost,
	signal: AbortSignal,
	hooks: CoreCodeTurnHooks,
	tracking: { pushed: boolean },
	contextSize: number,
	startTurn: () => Promise<string>
): Promise<CodeTurnResult> {
	const unregisterCheckpoint = registerSessionCheckpointHandler(host.id, (event, withdrawn) =>
		host.checkpointGate.prompt(event, signal, withdrawn)
	);
	const steps = stepSync(host, hooks, tracking);
	const rounds = roundPlacer(host);
	let turnId: string | null = null;
	let streamed = '';
	const usage = usageReporter(hooks, contextSize);
	let ending: CoreTurnEnding = { how: 'complete' };
	try {
		streamed = await awaitCoreTurn({
			sessionId: host.id,
			signal,
			startTurn: async () => {
				turnId = await startTurn();
				hooks.onAdmitted();
				return turnId;
			},
			cancelTurn: () => rpc.code_cancel_turn({ sessionId: host.id }),
			onDelta: (full) => {
				streamed = full;
			},
			onRound: rounds.onRound,
			onToolStep: (step) => {
				host.searchSteps = rounds.place(applyCoreToolStep(host.searchSteps, step), step);
				if (step.status !== 'running' && step.status !== CORE_STEP_PROGRESS) {
					steps.stepEnded(step);
				}
			},
			onSteeringTaken: (count) => steeringTaken(host, count),
			onUsage: usage
		});
	} catch (e) {
		ending = signal.aborted ? { how: 'aborted' } : { how: 'error', message: errMessage(e) };
	} finally {
		unregisterCheckpoint();
	}
	await steps.settled();
	// A turn that never started left nothing in core, and what core holds
	// for the session is an earlier turn's.
	const outcome = turnId ? await finishedOutcome(host.id, turnId) : null;
	return turnResultFromOutcome(outcome, streamed, ending);
}
