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
import type { CodeTurnResult } from '#lib/stores/code/coreOutcome.ts';
import { logDebug } from '#lib/debugLog.ts';
import type { CodeSendTurnRequest } from '#lib/ipc/gen/CodeSendTurnRequest.ts';
import type { CodeTurnLive } from '#lib/ipc/gen/CodeTurnLive.ts';
import type { CodeTurnOutcome } from '#lib/ipc/gen/CodeTurnOutcome.ts';
import type { SessionHelperConfig } from '#lib/code/db.ts';
import { startHostedTurn, type HostedTurn } from '#lib/delegates/hostedTools.ts';
import { helperPrompts, sessionHelpers } from '#lib/helpers/registry.ts';
import {
	applyCoreToolStep,
	awaitCoreTurn,
	CORE_STEP_PROGRESS
} from '#lib/stores/chat/coreDriver.ts';
import {
	CoreTurnLostError,
	CoreTurnStoppedError,
	type CoreTurnTape
} from '#lib/stores/chat/coreTurnAwait.ts';
import {
	endingOf,
	steeringFrom,
	turnResultFromOutcome,
	type CoreTurnEnding
} from '#lib/stores/code/coreOutcome.ts';
import { stepSync, usageReporter } from '#lib/stores/code/coreTurnSteps.ts';
import { roundPlacer } from '#lib/stores/code/coreRounds.ts';
import { addSubtaskCost, applySessionSubtaskEvent } from '#lib/stores/code/coreSubtasks.ts';
import { askOpenPrompts, registerCoreEventListener } from '#lib/stores/coreEventBridge.svelte.ts';
import { compactBeforeCoreTurn, type CompactionHooks } from '#lib/stores/code/coreCompaction.ts';
import { imagesOf, type CodeSessionHost } from '#lib/stores/code/types.ts';
import { finishedOutcome, toTurnHistory } from '#lib/stores/coreHistory.ts';
import { getSettings, turnReasoning } from '#lib/stores/settings.ts';
import { resolveBackendDescriptor, type BackendDescriptor } from '#lib/inference/descriptor.ts';
import { shellProject } from '#lib/skills/project.ts';
import { ioRoot } from '#lib/code/paths.ts';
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
		if (effect.notice && event.type === 'subtaskUpdate') {
			host.subtaskNotices.push({ id: event.subtask.id, text: effect.notice });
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
	/** What the turn did before this page came to it is shown (`attachCoreCodeTurn`). */
	onCaughtUp?: () => void;
}

function readOutcome(sessionId: string, turnId: string): Promise<CodeTurnOutcome | null> {
	return rpc.code_turn_outcome({ sessionId, turnId }).catch((e: unknown) => {
		logDebug('code', 'reading the turn from core failed', { id: sessionId, error: errMessage(e) });
		return null;
	});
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
		nameFrom: host.nameFrom,
		...(host.aloud ? { spoken: true } : {})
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
		return await followCoreTurn(host, signal, hooks, tracking, descriptor.contextSize, {
			start: async () => {
				const ack = await rpc.code_send_turn({
					req: {
						...codeTurnRequest(
							host,
							descriptor,
							opening,
							images,
							earlier,
							instructions,
							stored.length - 1
						),
						...(notes ? { shown: messageText(stored.at(-1)!.content) } : {})
					},
					desktop: hosted.desktop
				});
				return ack.turnId;
			}
		});
	} finally {
		hosted.end();
	}
}

/**
 * Follow turn `turnId`, which this page didn't send: another page did, or
 * core itself (the one that tells the session a watched background command
 * has ended, `code::notice`). First what it has done so far (`CodeTurnLive`),
 * once `prepare` has made the session ready for it, then its events as they
 * come: its text, its steps, steering and Stop, as for a turn sent here.
 */
export async function attachCoreCodeTurn(
	host: CodeSessionHost,
	signal: AbortSignal,
	turnId: string,
	hooks: CoreCodeTurnHooks,
	tracking: { pushed: boolean },
	prepare: (live: CodeTurnLive) => Promise<void> = async () => {}
): Promise<CodeTurnResult> {
	const backend = host.backend ? (host.snapshotPlain(host.backend) as BackendOverride) : null;
	const { contextSize } = resolveBackendDescriptor(backend ?? undefined);
	// While a page follows core's own turn, its questions come to that page
	// (`code::notice_prompts`).
	const follow = (following: boolean) =>
		rpc.code_notice_follow({ sessionId: host.id, turnId, following }).catch((e: unknown) => {
			logDebug('code', 'following the turn failed', { id: host.id, error: errMessage(e) });
		});
	let live: CodeTurnLive | null = null;
	try {
		return await followCoreTurn(host, signal, hooks, tracking, contextSize, {
			turnId,
			start: async () => {
				const running = await rpc.code_turn_live({ sessionId: host.id });
				// It has ended, or another has taken its place.
				if (running?.turnId !== turnId) throw new CoreTurnLostError();
				await prepare(running);
				if (running.notice) await follow(true);
				live = running;
				return turnId;
			},
			tape: () => live
		});
	} finally {
		if ((live as CodeTurnLive | null)?.notice) void follow(false);
	}
}

/**
 * Core's turn took the next `count` messages it was sent, after the steps so
 * far. `stored` is what they say: another page may have sent some of them.
 */
export function steeringTaken(host: CodeSessionHost, count: number, stored?: string[]): void {
	const sent = [...host.steeringSent];
	const taken = stored
		? stored.map((content) => {
				const steer = steeringFrom(content);
				const mine = sent.findIndex((m) => m.text === steer.text);
				return mine < 0 ? steer : sent.splice(mine, 1)[0];
			})
		: sent.splice(0, count);
	if (taken.length === 0) return;
	host.steeringSent = sent;
	const at = host.searchSteps.length;
	host.steeringDelivered = [...host.steeringDelivered, ...taken.map((steer) => ({ steer, at }))];
}

/** A turn to follow until it ends. */
interface CoreTurnToFollow {
	/** Its id, when core has started it already. */
	turnId?: string;
	/** Start it, or read how far it is. Resolves to its id. */
	start: () => Promise<string>;
	tape?: () => CoreTurnTape | null;
}

/** How a turn ended that the wait for it says failed with `error`. */
function endingFrom(
	error: unknown,
	outcome: CodeTurnOutcome | null,
	signal: AbortSignal
): CoreTurnEnding {
	if (signal.aborted || error instanceof CoreTurnStoppedError) return { how: 'aborted' };
	if (error instanceof CoreTurnLostError && outcome?.finished) return endingOf(outcome);
	return { how: 'error', message: errMessage(error) };
}

async function followCoreTurn(
	host: CodeSessionHost,
	signal: AbortSignal,
	hooks: CoreCodeTurnHooks,
	tracking: { pushed: boolean },
	contextSize: number,
	turn: CoreTurnToFollow
): Promise<CodeTurnResult> {
	const unregisterCheckpoint = registerSessionCheckpointHandler(host.id, (event, withdrawn) =>
		host.checkpointGate.prompt(event, signal, withdrawn)
	);
	let turnId: string | null = turn.turnId ?? null;
	const read = async () => (turnId ? readOutcome(host.id, turnId) : null);
	const steps = stepSync(host, hooks, tracking, read);
	const rounds = roundPlacer(host);
	let streamed = '';
	const usage = usageReporter(hooks, contextSize);
	let failure: unknown = null;
	try {
		streamed = await awaitCoreTurn({
			sessionId: host.id,
			signal,
			startTurn: async () => {
				turnId = await turn.start();
				host.coreTurn = turnId;
				hooks.onAdmitted();
				return turnId;
			},
			// A page that closes leaves a turn another page sent running.
			cancelTurn: () =>
				host.closed && host.followed
					? Promise.resolve(false)
					: rpc.code_cancel_turn({ sessionId: host.id }),
			isRunning: async (id) => {
				const outcome = await rpc.code_turn_outcome({ sessionId: host.id, turnId: id });
				return outcome !== null && !outcome.finished;
			},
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
			onSteeringTaken: (count, messages) => steeringTaken(host, count, messages),
			onUsage: usage,
			tape: turn.tape,
			onTapedSubtask: (event) => {
				const effect = applySessionSubtaskEvent(host, host.id, event);
				if (effect?.searchSteps) host.searchSteps = effect.searchSteps;
			},
			onCaughtUp: () => {
				hooks.onCaughtUp?.();
				askOpenPrompts(turn.tape?.()?.events ?? []);
			}
		});
	} catch (e) {
		failure = e;
	} finally {
		unregisterCheckpoint();
	}
	await steps.settled();
	// A turn that never started left nothing in core.
	const outcome = turnId ? await finishedOutcome(turnId, read) : null;
	const ending = failure ? endingFrom(failure, outcome, signal) : { how: 'complete' as const };
	return turnResultFromOutcome(outcome, streamed, ending);
}
