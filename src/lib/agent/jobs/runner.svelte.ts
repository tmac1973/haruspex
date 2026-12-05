/**
 * Job runner: owns run lifecycle — the queue, the reactive RunStates the UI
 * subscribes to (getCurrentRun, getActiveRuns), abort, and persistence
 * mirroring into `job_runs` / `job_run_steps` via the jobRuns store.
 *
 * Runs start side by side when the model has room for them: see `canStart`.
 * The Jobs tab's **One run at a time** turns that off, for benchmarks.
 *
 * What a run *does* is the job type's business: the runner builds a
 * JobRunContext (run-scoped capabilities) and dispatches to the type's
 * registered pipeline (./types). Nothing here branches on job_type.
 */

import { SvelteSet } from 'svelte/reactivity';
import type { ActiveJobRun } from '#lib/ipc/gen/ActiveJobRun.ts';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import type { ChecklistEntry } from '#lib/ipc/gen/ChecklistEntry.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { coreRunState } from '#lib/agent/jobs/coreSync.ts';
import { isSettledStatus, jobRunnerFor, RUNS_IN_APP_ONLY } from '#lib/agent/jobs/rustBridge.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import { getJobs } from '#lib/stores/jobs.svelte.ts';
import type { ResolvedToolCall } from '#lib/agent/parser.ts';
import type { Artifact, LintIssue } from '#lib/agent/tools/index.ts';
import type { CallStats, SearchStep } from '#lib/agent/loop.ts';
import type { SubtaskState } from '#lib/code/subtask.ts';
import type { ContextManagedInfo } from '#lib/agent/contextBudget.ts';
import {
	runEphemeralTurn,
	type EphemeralTurnOptions,
	type EphemeralTurnResult
} from '#lib/agent/runEphemeralTurn.ts';
import type { Usage } from '#lib/api.ts';
import { laneConcurrency, laneKey, withInferenceSlot } from '#lib/agent/inferenceQueue.svelte.ts';
import { runWithAutoApprove } from '#lib/stores/approvalOverride.ts';
import { jobSandboxId, releaseSandbox } from '#lib/sandbox/sandbox.ts';
import { forgetWorkingDir, setWorkingDirState } from '#lib/stores/session.svelte.ts';
import { getJob, type JobWithSteps, type JobType } from '#lib/stores/jobs.svelte.ts';
import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
import {
	getActiveLocalModelFilename,
	getJobKeepAwake,
	getLiveSettings,
	getSettings,
	updateSettings,
	type SamplingParams
} from '#lib/stores/settings.ts';
import { parseModelAdvanced } from '#lib/agent/jobs/modelAdvanced.ts';
import { backendOverrideFor, jobBackendOverride } from '#lib/agent/jobs/jobBackend.ts';
import type { ModelColumns } from '#lib/agent/jobs/chainModel.ts';
import { modelFormFromColumns, modelFormSummary } from '#lib/agent/jobs/jobModelForm.ts';
// The registration barrel, deliberately — importing it registers the built-in
// job types before the first dispatch can happen.
import { getJobType, type JobRunContext, type PlannedStep } from '#lib/agent/jobs/types/index.ts';
import { pausedByLean } from '#lib/agent/jobs/types/lean.ts';
import { markStepDone, markStepsStopped, newRunningStep } from '#lib/agent/steps.ts';
import {
	createJobRun,
	getJobRun,
	loadRunsForJob,
	markRunFinished,
	setRunResult,
	setRunEnvironment,
	setStepStatsProvider,
	type JobRunStatus,
	type StepStats,
	type TurnKindStats
} from '#lib/stores/jobRuns.svelte.ts';
import { logDebug } from '#lib/debugLog.ts';
import { setKeepAwake } from '#lib/agent/jobs/keepAwake.ts';
import {
	noteRunToolCall,
	reflectionPrompt,
	reportTrace,
	takeRunTrace,
	REFLECTION_SYSTEM_PROMPT
} from '#lib/harnessFeedback/reflection.ts';
import { FEEDBACK_TOOL } from '#lib/harnessFeedback/report.ts';
import { errMessage } from '#lib/utils/error.ts';

export type RunStatus = 'running' | 'succeeded' | 'failed' | 'cancelled' | 'needs_input';
export type StepStatus = 'pending' | 'running' | 'succeeded' | 'failed' | 'cancelled';

/**
 * The per-job model behavior every turn of this job runs under. Resolved
 * here, once, rather than in each pipeline: `runJobTurn` already owns the
 * workspace dir, backend and abort signal, and these belong in the same set —
 * so all four job types get the controls and none can drift.
 */
function jobTurnPolicy(job: JobWithSteps): {
	thinkingEnabled: boolean | null;
	reasoningEffort: string | null;
	samplingSource: 'server' | 'profile' | 'custom';
	samplingParams: SamplingParams | null;
	scaleResponseToContext: boolean;
} {
	const advanced = parseModelAdvanced(job.model_advanced);
	const mode = advanced.reasoning.mode;
	return {
		thinkingEnabled: mode === 'inherit' ? null : mode === 'on',
		reasoningEffort: advanced.reasoning.effort,
		samplingSource: advanced.sampling.source,
		samplingParams: advanced.sampling.params,
		// A job on a big-window model gets a response cap to match.
		scaleResponseToContext: true
	};
}

/**
 * The resolved backend a job's turns run against: the job's remote override
 * when configured, otherwise the global Settings backend. Context size and
 * vision capability are read off this descriptor — an override carries its
 * own values (with global fallback when it omits them, matching the
 * pre-descriptor runner), so there is no parallel capability plumbing here.
 */
function jobDescriptor(job: JobWithSteps) {
	return resolveBackendDescriptor(jobBackendOverride(job));
}

/**
 * A model a single turn may run on instead of the job's, described the way
 * `jobDescriptor` describes the job's own: same descriptor path, so the
 * Settings model (a null URL) falls back to the global values exactly as a
 * job without an override does.
 */
function describeModel(cols: ModelColumns): {
	label: string;
	vision: boolean;
	contextSize: number;
} {
	const descriptor = resolveBackendDescriptor(backendOverrideFor(cols));
	return {
		label: modelFormSummary(modelFormFromColumns(cols)),
		vision: descriptor.vision,
		contextSize: descriptor.contextSize
	};
}

/**
 * What a run executes under, as the stats card reports it.
 *
 * Resolved here at run start and persisted with the run, because the job's
 * settings are editable afterwards: reading them back at display time would
 * relabel a finished run's token table with a model that never touched it.
 * The reasoning fields are the job's own choice where it made one, and the
 * global Settings value where it inherits — i.e. what the turns actually ran
 * with, not the literal config.
 */
export interface RunEnvironment {
	/** Model name for display. Local runs report the active GGUF's filename. */
	modelId: string | null;
	/** Resolved reasoning toggle: the job's override, else the global setting. */
	modelThinking: boolean | null;
	/** Resolved reasoning effort, or null when none is selected. */
	modelEffort: string | null;
	contextSize: number | null;
}

function runEnvironment(job: JobWithSteps): RunEnvironment {
	const descriptor = jobDescriptor(job);
	const policy = jobTurnPolicy(job);
	const settings = getSettings();
	// llama-server serves one model and ignores the name, so the descriptor
	// reports the 'default' placeholder — the GGUF filename is the only thing
	// that identifies what actually answered.
	const local = getActiveLocalModelFilename().replace(/\.gguf$/i, '');
	const modelId =
		descriptor.kind === 'local' || descriptor.modelId === 'default'
			? local || 'local model'
			: descriptor.modelId;
	return {
		modelId,
		modelThinking: policy.thinkingEnabled ?? settings.thinkingEnabled,
		modelEffort: policy.reasoningEffort ?? settings.reasoningEffort,
		contextSize: descriptor.contextSize
	};
}

/**
 * Run one ephemeral agent turn for a job under the shared harness: flip
 * `waitingForSlot` on the active run while it queues for an inference slot,
 * auto-approve tool calls (jobs are unattended), and inject the per-job
 * defaults — workspace dir (the turn's own `workingDir` when it has one, else
 * the job's; an empty string from the DB → null so fs_* tools drop out), backend override, abort signal, and the job's settings for any
 * subtasks a `delegate` call starts — on top of `opts`. Used by the
 * regular step, audit-sample, and cluster-verify turns.
 *
 * `opts` is spread first so the job's own policy wins: a pipeline must not be
 * able to re-enable reasoning on a job whose owner turned it off.
 */
function runJobTurn(
	job: JobWithSteps,
	runId: number,
	abort: AbortController,
	{
		model,
		workingDir,
		...opts
	}: Omit<EphemeralTurnOptions, 'workingDir' | 'backend' | 'signal' | 'jobSubtasks'> & {
		turnKind?: string;
		model?: ModelColumns;
		workingDir?: string;
	}
): Promise<EphemeralTurnResult> {
	updateRun(runId, (r) => ({ ...r, waitingForSlot: true }));
	// A turn on its own model takes that model's backend, so it queues on that
	// server's slot lane and its context size rides on the override. Vision is
	// the model's too, unless the pipeline decided it.
	const backend = model ? backendOverrideFor(model) : jobBackendOverride(job);
	if (model && opts.visionSupported === undefined) {
		opts = { ...opts, visionSupported: describeModel(model).vision };
	}
	return withInferenceSlot(
		{
			consumer: { kind: 'job', jobName: liveRun(runId)?.jobName ?? `Job ${job.id}` },
			backend,
			priority: slotPriority(job),
			signal: abort.signal,
			onAdmitted: () => updateRun(runId, (r) => ({ ...r, waitingForSlot: false })),
			onRequeue: (t) => updateRun(runId, (r) => ({ ...r, waitingForSlot: t !== null }))
		},
		async (slot) => {
			// Set for the duration of the turn so onCallStats can attribute each
			// call, and always cleared — a leaked kind would mis-label the next
			// turn's calls, which is worse than not labelling them at all.
			turnKinds.set(runId, opts.turnKind ?? null);
			try {
				const observability = observabilityCallbacks(runId);
				const policy = jobTurnPolicy(job);
				return await runWithAutoApprove(() =>
					runEphemeralTurn({
						// Ordering is the contract: observability is a default a
						// pipeline may replace, the job's policy outranks the
						// pipeline, and the runner owns the rest outright.
						...observability,
						...opts,
						...policy,
						workingDir: workingDir || job.working_dir || null,
						backend,
						signal: abort.signal,
						jobRunId: runId,
						slot,
						// Offered only while Settings → Feedback has it on.
						feedback: { source: runSource(job, runId) },
						onToolEnd: (call, result, ...rest) => {
							noteRunToolCall(runId, call.name, call.arguments, result);
							opts.onToolEnd?.(call, result, ...rest);
						},
						// Offered only where a stage lists `delegate`.
						jobSubtasks: {
							thinkingEnabled: policy.thinkingEnabled,
							reasoningEffort: policy.reasoningEffort,
							samplingSource: policy.samplingSource,
							samplingParams: policy.samplingParams,
							onCallStats: observability.onCallStats
						}
					})
				);
			} finally {
				turnKinds.delete(runId);
			}
		}
	);
}

/** The concrete steps a run executes — each registered type plans its own. */
function planSteps(job: JobWithSteps): PlannedStep[] {
	return getJobType(job.job_type)?.planSteps(job) ?? [];
}

/**
 * One entry of a step's live sub-checklist (see RunStepState.checklist).
 * Generic on purpose: any type whose stage fans out over enumerable work
 * (the coding loop's TODO items, potentially audit's samples) can render
 * per-entry progress without a custom run-view component.
 */
export interface StepChecklistEntry {
	label: string;
	status: 'todo' | 'running' | 'done' | 'blocked';
	/** Short annotation shown after the label (e.g. "attempt 2/3"). */
	detail?: string;
}

/**
 * How much of a step went to reasoning rather than answering.
 *
 * `totalMs` is the summed duration of the step's model calls, not its
 * wall-clock elapsed time — tool execution, file writes and git commits
 * happen between calls and are nobody's thinking. Comparing `reasoningMs`
 * against step elapsed would understate the share.
 */
export interface StepThinkingStats {
	reasoningMs: number;
	totalMs: number;
	reasoningTokens: number;
	totalTokens: number;
	/**
	 * Prompt tokens summed across the step's calls — tokens *processed*, not
	 * context size. One step is many independent turns (guided planning writes
	 * one phase file per turn), and every call re-sends its own prompt, so this
	 * counts re-sends by design. Locally llama.cpp reuses the KV cache for a
	 * shared prefix so they aren't recomputed; on a metered backend they are
	 * real spend.
	 */
	promptTokens: number;
	/**
	 * Largest single call's prompt — the high-water mark against the context
	 * window. The live gauge can't show this: it tracks the call in flight and
	 * resets whenever the step starts a fresh turn.
	 */
	peakPromptTokens: number;
	/**
	 * True only while every call in the step reported its own reasoning split.
	 * One estimated call makes the step's figure an estimate — the honest
	 * reading, and what stops the UI marking a mixed step as exact.
	 */
	reasoningExact: boolean;
	/** Number of model calls folded in — the sample size behind the estimate. */
	calls: number;
	/**
	 * Times the loop cut the conversation to fit the window: in-loop trims
	 * and pre-send fits together. A step that never ran short has 0.
	 */
	trimEvents: number;
	/** The worst of those cuts, or null when there were none. */
	pressureMax: ContextPressure | null;
	/**
	 * The same figures split by the kind of turn that produced them, keyed by
	 * the label a pipeline passed as `turnKind`. Absent for a step whose turns
	 * declared none.
	 *
	 * Exists to answer a question the step totals cannot: within Planning,
	 * how much of the reasoning went on writing phase files versus repairing
	 * them? Reasoning was 88% of everything run 47 generated, and deciding
	 * where to turn it down needs the split, not the total.
	 */
	byKind?: Record<string, KindThinkingStats>;
}

/**
 * How hard a step ran into its context window, mildest first: `trim` stubbed
 * old tool results, `fit` cut more before a send, `forced` had to halve
 * messages to fit at all.
 */
export type ContextPressure = 'trim' | 'fit' | 'forced';

const PRESSURE_RANK: Record<ContextPressure, number> = { trim: 1, fit: 2, forced: 3 };

/** The worse of two pressures. */
function worse(a: ContextPressure | null, b: ContextPressure): ContextPressure {
	return a && PRESSURE_RANK[a] >= PRESSURE_RANK[b] ? a : b;
}

/** An empty tally, for an event that arrives before the step's first call. */
function emptyStats(): StepThinkingStats {
	return {
		reasoningMs: 0,
		totalMs: 0,
		reasoningTokens: 0,
		totalTokens: 0,
		promptTokens: 0,
		peakPromptTokens: 0,
		reasoningExact: true,
		calls: 0,
		trimEvents: 0,
		pressureMax: null
	};
}

/** Fold one trim or fit into a step's totals. */
export function addContextEvent(
	prev: StepThinkingStats | null,
	info: ContextManagedInfo
): StepThinkingStats {
	const base = prev ?? emptyStats();
	const kind: ContextPressure = info.kind === 'trim' ? 'trim' : info.forced ? 'forced' : 'fit';
	return {
		...base,
		trimEvents: base.trimEvents + 1,
		pressureMax: worse(base.pressureMax, kind)
	};
}

/** One turn kind's share of a step. */
export interface KindThinkingStats {
	calls: number;
	totalTokens: number;
	reasoningTokens: number;
	reasoningMs: number;
	totalMs: number;
}

/** Fold one call's stats into the tally for the turn kind that produced it. */
function addKindStats(
	prev: Record<string, KindThinkingStats> | undefined,
	kind: string | null,
	call: CallStats
): Record<string, KindThinkingStats> | undefined {
	if (!kind) return prev;
	const at = prev?.[kind];
	return {
		...prev,
		[kind]: {
			calls: (at?.calls ?? 0) + 1,
			totalTokens: (at?.totalTokens ?? 0) + call.completionTokens,
			reasoningTokens: (at?.reasoningTokens ?? 0) + call.reasoningTokens,
			reasoningMs: (at?.reasoningMs ?? 0) + call.reasoningMs,
			totalMs: (at?.totalMs ?? 0) + call.durationMs
		}
	};
}

/** Fold one call's stats into a step's running totals. */
export function addCallStats(
	prev: StepThinkingStats | null,
	call: CallStats,
	kind: string | null = null
): StepThinkingStats {
	return {
		byKind: addKindStats(prev?.byKind, kind, call),
		reasoningMs: (prev?.reasoningMs ?? 0) + call.reasoningMs,
		totalMs: (prev?.totalMs ?? 0) + call.durationMs,
		reasoningTokens: (prev?.reasoningTokens ?? 0) + call.reasoningTokens,
		totalTokens: (prev?.totalTokens ?? 0) + call.completionTokens,
		promptTokens: (prev?.promptTokens ?? 0) + call.promptTokens,
		peakPromptTokens: Math.max(prev?.peakPromptTokens ?? 0, call.promptTokens),
		reasoningExact: (prev?.reasoningExact ?? true) && call.reasoningExact,
		calls: (prev?.calls ?? 0) + 1,
		trimEvents: prev?.trimEvents ?? 0,
		pressureMax: prev?.pressureMax ?? null
	};
}

/**
 * The wire shape of a step's totals, or null when it ran no model calls —
 * which is a real state (a checkpoint stage waiting on the user) and must
 * persist as "not recorded" rather than as zeros.
 */
export function stepStatsWire(stats: StepThinkingStats | null): StepStats | null {
	if (!stats || stats.calls === 0) return null;
	return {
		tokens_prompt: stats.promptTokens,
		tokens_completion: stats.totalTokens,
		tokens_reasoning: stats.reasoningTokens,
		tokens_reasoning_exact: stats.reasoningExact,
		peak_prompt_tokens: stats.peakPromptTokens,
		model_calls: stats.calls,
		reasoning_ms: stats.reasoningMs,
		total_ms: stats.totalMs,
		turn_stats: stats.byKind ? JSON.stringify(wireKinds(stats.byKind)) : null,
		trim_events: stats.trimEvents,
		pressure_max: stats.pressureMax
	};
}

/** `byKind` in the persisted shape — snake_case, matching StepStats. */
function wireKinds(byKind: Record<string, KindThinkingStats>): Record<string, TurnKindStats> {
	return Object.fromEntries(
		Object.entries(byKind).map(([kind, k]) => [
			kind,
			{
				calls: k.calls,
				tokens_completion: k.totalTokens,
				tokens_reasoning: k.reasoningTokens,
				reasoning_ms: k.reasoningMs,
				total_ms: k.totalMs
			}
		])
	);
}

// The store closes steps for every job type; the totals live here. Registering
// once means a job type added later records its tokens without touching any of
// the nine finish call sites. See `setStepStatsProvider`.
setStepStatsProvider((runId, ordering) => {
	const run = liveRun(runId);
	return run ? stepStatsWire(run.steps[ordering]?.thinking ?? null) : null;
});

/**
 * The inverse of `stepStatsWire`: a persisted row read back into the same
 * shape a live step carries. One shape means the stats card renders a finished
 * run and a running one with one component, instead of two that drift.
 */
export function stepStatsFromWire(stats: StepStats | null): StepThinkingStats | null {
	if (!stats) return null;
	return {
		reasoningMs: stats.reasoning_ms,
		totalMs: stats.total_ms,
		reasoningTokens: stats.tokens_reasoning,
		totalTokens: stats.tokens_completion,
		promptTokens: stats.tokens_prompt,
		peakPromptTokens: stats.peak_prompt_tokens,
		reasoningExact: stats.tokens_reasoning_exact,
		calls: stats.model_calls,
		trimEvents: stats.trim_events ?? 0,
		pressureMax: stats.pressure_max ?? null
	};
}

export interface RunStepState {
	index: number;
	promptAuthored: string;
	/** With the previous step's output prepended (step 0 == authored). */
	promptRendered: string;
	deepResearch: boolean;
	/** Stage description for named-stage types (guided planning); null = the
	 *  step is a prompt and the run view renders promptAuthored instead. */
	description: string | null;
	/** Live sub-checklist rendered inside the step card (display-only, not
	 *  persisted); null for steps without enumerable sub-work. */
	checklist: StepChecklistEntry[] | null;
	status: StepStatus;
	streaming: string;
	output: string;
	/**
	 * This step's reasoning, session-only — deliberately never persisted to
	 * job_runs (an overnight run's traces are large and their value decays
	 * fast). Accumulated across the step's model calls, since one step is a
	 * multi-iteration agent loop.
	 */
	reasoning: string;
	/** Latest prompt/completion token usage reported by this step's calls. */
	usage: { promptTokens: number; completionTokens: number } | null;
	/**
	 * Thinking-vs-answering totals for the step, summed over its model calls.
	 * Token and millisecond figures are apportioned estimates — see
	 * `CallStats`. Display-only, like `checklist` below.
	 */
	thinking: StepThinkingStats | null;
	error: string | null;
	searchSteps: SearchStep[];
	/**
	 * Soft warning emitted when the rendered prompt is suspiciously large
	 * relative to the active context budget (~80%). The step still runs;
	 * the UI just shows the warning so the user knows why the model
	 * truncated or returned poor output. Null when within budget.
	 */
	sizeWarning: string | null;
	startedAt: number | null;
	finishedAt: number | null;
}

export interface RunState {
	/** Persisted job_runs.id from the DB. */
	id: number;
	jobId: number;
	jobName: string;
	/** Job type, so the run view can render type-specific progress (e.g. the
	 *  named guided_planning stages). */
	jobType: JobType;
	/**
	 * Context window of the model THIS run uses — the job's override when it
	 * has one, else the Settings backend. Carried on the run so the UI can
	 * gauge a step's token usage against the right ceiling instead of the
	 * globally-active model's.
	 */
	contextSize: number;
	/** Model / reasoning settings this run executes under. See RunEnvironment. */
	environment: RunEnvironment;
	steps: RunStepState[];
	currentStepIndex: number;
	status: RunStatus;
	error: string | null;
	/**
	 * True while the active step is parked in the app's inference queue
	 * (e.g. waiting behind a chat turn). UI renders a "waiting" hint so
	 * the run doesn't look frozen.
	 */
	waitingForSlot: boolean;
	startedAt: number;
	finishedAt: number | null;
}

/**
 * Snapshot of everything the runner needs to execute a queued run.
 * We capture this at enqueue time so subsequent edits to the underlying
 * job don't change what an already-queued run does — matches the
 * snapshotted prompts in `job_run_steps`.
 */
interface QueuedRun {
	runId: number;
	job: JobWithSteps;
	trigger: RunTrigger;
}

export interface PendingQueueEntry {
	runId: number;
	jobId: number;
	jobName: string;
	trigger: RunTrigger;
}

/**
 * Every run started this session that hasn't settled, plus the focused run
 * after it ends, so the run view can show its result until Close.
 */
let runs = $state<RunState[]>([]);
/** The run the Jobs tab's run view follows. See `getCurrentRun`. */
let focusedId = $state<number | null>(null);
let pending = $state<QueuedRun[]>([]);
/**
 * Runs `haruspex-core` has queued (see rustBridge.ts). They wait in its
 * queue, not this one, and are shown beside `pending`.
 */
let corePending = $state<PendingQueueEntry[]>([]);
/**
 * The runs in `runs` that `haruspex-core` owns. Their state is read back
 * from the database, they are cancelled over RPC, and the core holds the
 * machine awake for them.
 */
const coreRuns = new SvelteSet<number>();
// Bookkeeping the UI never renders, so plain Maps, not SvelteMaps.
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const aborts = new Map<number, AbortController>();

/** What a started run holds until it settles, for `canStart` to weigh. */
interface Admitted {
	jobId: number;
	lane: string;
	workingDir: string;
	asksUser: boolean;
}
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const admitted = new Map<number, Admitted>();

// Hold the machine awake for as long as there is work. The scheduler ticker
// and every pipeline are JS in the webview, so an OS suspend doesn't just
// pause inference — it stalls the run loop outright, and since the process
// survives, the run isn't swept into 'interrupted' either; it sits at
// 'running' until someone notices. A module-level $effect.root (same pattern
// as the queued-send watcher in stores/chat.svelte.ts) derives the intent
// from the state that already exists rather than from calls sprinkled
// through startRun / finalizeRun / drain, so no path can forget one.
// Batching is a bonus: a finish that immediately drains the next queued run
// settles as a single no-op instead of a release/acquire round trip.
// Settings → General → Keep the computer awake picks which runs count.
$effect.root(() => {
	$effect(() => {
		const mode = getJobKeepAwake();
		const holds = (type: JobType) =>
			mode === 'all' || (mode === 'except-home' && !getJobType(type)?.background);
		setKeepAwake(
			runs.some((r) => r.status === 'running' && !coreRuns.has(r.id) && holds(r.jobType)) ||
				pending.some((q) => holds(q.job.job_type))
		);
	});
});

function liveRun(runId: number): RunState | undefined {
	return runs.find((r) => r.id === runId);
}

function updateRun(runId: number, change: (run: RunState) => RunState): void {
	if (!liveRun(runId)) return;
	runs = runs.map((r) => (r.id === runId ? change(r) : r));
}

function isActive(run: RunState): boolean {
	return run.status === 'running' || run.status === 'needs_input';
}

/**
 * The run the Jobs tab's run view shows: the first run started while no
 * other was in view, kept after it ends until Close or the next run takes
 * its place. Other runs going at the same time are in `getActiveRuns`.
 */
export function getCurrentRun(): RunState | null {
	return runs.find((r) => r.id === focusedId) ?? null;
}

/** Runs going now (running or waiting on the user), oldest first. */
export function getActiveRuns(): RunState[] {
	return runs.filter(isActive);
}

/**
 * Every run this session holds: the ones going now, the run view's finished
 * one, and any that just ended and are still settling. Oldest first.
 */
export function getHeldRuns(): RunState[] {
	return runs;
}

/** A run this session holds: one going now, or the run view's finished one. */
export function getRun(runId: number): RunState | null {
	return liveRun(runId) ?? null;
}

/** A job's run that is going now, or null. */
export function getActiveRunForJob(jobId: number): RunState | null {
	return runs.find((r) => r.jobId === jobId && isActive(r)) ?? null;
}

/** Show `runId` in the run view, when it is a run this session holds. */
export function focusRun(runId: number): void {
	if (liveRun(runId)) focusedId = runId;
}

/** The runs waiting to start, in this window's queue and in `haruspex-core`'s. */
export function getPendingQueue(): PendingQueueEntry[] {
	return [
		...pending.map((q) => ({
			runId: q.runId,
			jobId: q.job.id,
			jobName: q.job.name,
			trigger: q.trigger
		})),
		...corePending
	];
}

export function getQueueDepth(): number {
	return pending.length + corePending.length;
}

/**
 * Take a queued run out of the queue, so it never starts. True when it was
 * queued. Deleting a queued run's row must come through here: the queue is
 * in memory, and a run deleted only from the database still started when
 * the run ahead of it finished.
 */
export function removeQueuedRun(runId: number): boolean {
	if (dropCorePending((q) => q.runId === runId) > 0) return true;
	const before = pending.length;
	pending = pending.filter((q) => q.runId !== runId);
	return pending.length < before;
}

/** Take every queued run of a job out of the queue. How many went. */
export function removeQueuedRunsForJob(jobId: number): number {
	const before = pending.length;
	pending = pending.filter((q) => q.job.id !== jobId);
	return before - pending.length + dropCorePending((q) => q.jobId === jobId);
}

/**
 * Take the matching runs out of `haruspex-core`'s queue: cancelled there, so
 * they never start, and off the list here at once. How many went.
 */
function dropCorePending(match: (q: PendingQueueEntry) => boolean): number {
	const gone = corePending.filter(match);
	if (gone.length === 0) return 0;
	corePending = corePending.filter((q) => !match(q));
	for (const q of gone) cancelInCore(q.runId);
	return gone.length;
}

function cancelInCore(runId: number): void {
	void rpc
		.jobs_cancel_run({ runId })
		.catch((e: unknown) => console.warn(`Run ${runId} was not cancelled:`, errMessage(e)));
}

/** Whether `runId` is in progress. Its row must not be deleted. */
export function isRunRunning(runId: number): boolean {
	return liveRun(runId)?.status === 'running';
}

/** Close the run view's finished run; it moves to another run going now, if any. */
export function clearCurrentRun(): void {
	const shown = getCurrentRun();
	if (shown?.status === 'running') return;
	if (shown && !admitted.has(shown.id)) {
		runs = runs.filter((r) => r.id !== shown.id);
		coreRuns.delete(shown.id);
	}
	focusedId = getActiveRuns().find((r) => r.id !== shown?.id)?.id ?? null;
}

/** Jobs tab → One run at a time: no run starts beside another while it's on. */
export function getOneRunAtATime(): boolean {
	return getLiveSettings().jobsOneAtATime;
}

export function setOneRunAtATime(on: boolean): void {
	updateSettings({ jobsOneAtATime: on });
	if (!on) drain();
}

/**
 * How a run was started.
 *
 * `chained` is a run another run started — today, a coding run that a
 * guided-planning run handed off to. It is unattended like `scheduled`, but it
 * is allowed to start, because the pipeline it reaches has been made
 * non-interactive for exactly this case.
 */
/**
 * 'email': Research by email's inbox watcher saw a request arrive.
 * 'github': GitHub requests' poll saw an issue change.
 */
export type RunTrigger = 'manual' | 'scheduled' | 'chained' | 'email' | 'github';

export async function enqueue(
	jobId: number,
	trigger: RunTrigger = 'manual'
): Promise<number | null> {
	const job = await getJob(jobId);
	if (!job) {
		logDebug('jobs', 'enqueue failed: job not found', { jobId, trigger });
		return null;
	}
	const where = jobRunnerFor(job.job_type);
	if (where === 'core') return enqueueInCore(job, trigger);
	if (where === 'none') return refuseInBrowser(jobId, trigger);
	const def = getJobType(job.job_type);
	if (!def) {
		logDebug('jobs', 'enqueue failed: job type not registered', { jobId, type: job.job_type });
		return null;
	}
	// Lean mode runs research jobs alone. A scheduled run is skipped, not
	// queued: the scheduler has already moved the job's next due time on.
	if (pausedByLean(job.job_type)) {
		logDebug('jobs', 'enqueue skipped: paused by lean mode', {
			jobId,
			type: job.job_type,
			trigger
		});
		return null;
	}
	// Platform-gated types (autonomous coding needs the shell plumbing) — this
	// await is the authoritative check; the UI's availability cache only hides
	// the option.
	if (def.available && !(await def.available())) {
		logDebug('jobs', 'enqueue failed: job type unavailable on this platform', {
			jobId,
			type: job.job_type
		});
		return null;
	}
	// Types without planned steps (guided planning) drive their own stages —
	// the run is driven by config + interactive Q&A, not a step pipeline.
	if (def.hasPlannedSteps && job.steps.length === 0) {
		logDebug('jobs', 'enqueue failed: no steps', { jobId });
		return null;
	}

	const runId = await createJobRun(
		jobId,
		trigger,
		planSteps(job).map((s) => s.authored)
	);
	if (runId === null) {
		console.warn(`Job ${jobId} did not run: its run could not be saved (${trigger})`);
		return null;
	}

	const queued: QueuedRun = { runId, job, trigger };

	if (!canStart(job)) {
		if (trigger === 'chained') {
			// A chain's next stage goes ahead of runs queued by hand: it is the
			// rest of a run already under way. Behind any chained run already
			// queued, so stages keep their order.
			const firstUnchained = pending.findIndex((q) => q.trigger !== 'chained');
			if (firstUnchained === -1) pending.push(queued);
			else pending.splice(firstUnchained, 0, queued);
		} else {
			pending.push(queued);
		}
		logDebug('jobs', 'queued behind active run', {
			runId,
			jobId,
			trigger,
			depth: pending.length
		});
		return runId;
	}

	startRun(queued);
	return runId;
}

/**
 * A browser has no runner for a type the desktop window runs. Say so where
 * the user asked; a trigger nobody watches just doesn't start the job.
 */
async function refuseInBrowser(jobId: number, trigger: RunTrigger): Promise<null> {
	logDebug('jobs', 'enqueue failed: this type runs in the app only', { jobId, trigger });
	if (trigger === 'manual') {
		const { showToast } = await import('#lib/stores/toasts.svelte.ts');
		showToast(RUNS_IN_APP_ONLY, { kind: 'error' });
	}
	return null;
}

/**
 * Start a run of a job `haruspex-core` owns. The core checks, queues and runs
 * it; this window only shows it. Null when the core refused (lean mode pauses
 * the type, the job has no steps), as `enqueue` returns for its own refusals.
 */
async function enqueueInCore(job: JobWithSteps, trigger: RunTrigger): Promise<number | null> {
	let runId: number;
	try {
		runId = await rpc.jobs_run_now({ jobId: job.id, trigger });
	} catch (e) {
		logDebug('jobs', 'enqueue failed: the core refused the run', {
			jobId: job.id,
			trigger,
			error: errMessage(e)
		});
		return null;
	}
	coreRuns.add(runId);
	// Where it stands, from the core itself rather than a guess: its place in
	// the queue, or the run if it is already going. A run started by hand is
	// shown even when it was over before this window looked.
	void rpc
		.jobs_list_active()
		.then(syncCoreActiveRuns)
		.catch((e: unknown) => console.warn('The running jobs could not be listed:', errMessage(e)));
	void refreshCoreRun(runId, null, trigger === 'manual').catch((e: unknown) =>
		console.warn(`Run ${runId} could not be shown:`, errMessage(e))
	);
	return runId;
}

function admission(job: JobWithSteps): Admitted {
	return {
		jobId: job.id,
		lane: laneKey(jobBackendOverride(job)),
		workingDir: job.working_dir ?? '',
		// The types that can't be scheduled are the ones that interview the user.
		asksUser: getJobType(job.job_type)?.supportsSchedule === false
	};
}

/**
 * Whether `job` may start now, beside the runs already going. Alone it
 * always may. Beside others it waits when:
 * - One run at a time is on, or lean mode is (it runs research alone).
 * - The same job is running: a second run of it would only race the first.
 * - Its lane has no free slot: Settings → Inference → Parallel streams for
 *   the local model, the server's slots for a remote one. A run on another
 *   lane never waits for this one.
 * - A run going now works in the same folder: two runs writing one checkout
 *   would trip over each other.
 * - Both may ask the user something: two interviews at once is one too many.
 */
function canStart(job: JobWithSteps): boolean {
	if (admitted.size === 0) return true;
	const settings = getLiveSettings();
	if (settings.jobsOneAtATime || settings.leanMode) return false;
	const me = admission(job);
	const others = [...admitted.values()];
	if (others.some((o) => o.jobId === me.jobId)) return false;
	if (me.asksUser && others.some((o) => o.asksUser)) return false;
	if (me.workingDir && others.some((o) => o.workingDir === me.workingDir)) return false;
	const limit = laneConcurrency(jobBackendOverride(job));
	return limit === null || others.filter((o) => o.lane === me.lane).length < limit;
}

function startRun(queued: QueuedRun): void {
	const { runId, job } = queued;
	const abort = new AbortController();
	aborts.set(runId, abort);
	admitted.set(runId, admission(job));
	// The run's Python sandbox saves into the job's folder, not a chat's.
	setWorkingDirState(jobSandboxId(runId), job.working_dir ? job.working_dir : null);

	const planned = planSteps(job);
	const environment = runEnvironment(job);
	// Fire-and-forget: a failed environment write costs the stats card its
	// model label, which must never be a reason a run does not start.
	void setRunEnvironment(runId, environment);
	const run: RunState = {
		id: runId,
		jobId: job.id,
		jobName: job.name,
		jobType: job.job_type,
		contextSize: environment.contextSize ?? 0,
		environment,
		steps: planned.map((s, i) => ({
			index: i,
			promptAuthored: s.authored,
			// Steps that render their prompt at execution time (audit sample
			// wrapping, guided stages) start blank; the type's planner pre-fills
			// the rest (research step 0 has no prepend, so it shows as-authored).
			promptRendered: s.initialRendered ?? '',
			deepResearch: s.deepResearch,
			description: s.description ?? null,
			checklist: null,
			status: 'pending',
			streaming: '',
			output: '',
			reasoning: '',
			usage: null,
			thinking: null,
			error: null,
			searchSteps: [],
			sizeWarning: null,
			startedAt: null,
			finishedAt: null
		})),
		currentStepIndex: 0,
		status: 'running',
		error: null,
		waitingForSlot: false,
		startedAt: Date.now(),
		finishedAt: null
	};
	// The run view moves to a new run unless it is showing one still going.
	// A finished run it showed goes with it, unless that run is still settling.
	const shown = getCurrentRun();
	if (shown && isActive(shown)) {
		runs = [...runs, run];
	} else {
		runs = [...runs.filter((r) => r.id !== shown?.id || admitted.has(r.id)), run];
		focusedId = runId;
	}

	void runPipeline(queued, abort);
}

/** Start every queued run that may start now, in queue order. */
function drain(): void {
	for (const next of [...pending]) {
		if (!canStart(next.job)) continue;
		pending = pending.filter((q) => q !== next);
		startRun(next);
	}
}

function patchStep(runId: number, stepIndex: number, patch: Partial<RunStepState>): void {
	updateRun(runId, (r) => ({
		...r,
		steps: r.steps.map((s, i) => (i === stepIndex ? { ...s, ...patch } : s))
	}));
}

/**
 * Observability hooks attached to every job turn, whatever the type and
 * whether or not the pipeline opted into stream callbacks.
 *
 * Attribution follows `currentStepIndex` — the same "which step is live"
 * signal the runner already uses to pin an error to a step — resolved at call
 * time rather than captured, because one `runJobTurn` call can outlive the
 * step index it started under. A pipeline that never calls
 * `setCurrentStepIndex` folds everything into step 0, exactly as its errors
 * already would.
 */
/**
 * Each run's kind of turn in flight; absent when the pipeline did not say.
 *
 * A cursor rather than a parameter: `onCallStats` fires from inside the agent
 * loop, several frames below the call that knows what kind of turn this is.
 * Keyed by run, since runs go side by side; a run makes one turn at a time.
 */
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const turnKinds = new Map<number, string | null>();

function observabilityCallbacks(runId: number) {
	const liveStep = () => liveRun(runId)?.currentStepIndex ?? 0;
	return {
		onUsageUpdate: (usage: Usage) =>
			patchStep(runId, liveStep(), {
				usage: { promptTokens: usage.prompt_tokens, completionTokens: usage.completion_tokens }
			}),
		onCallStats: (stats: CallStats) => {
			const run = liveRun(runId);
			if (!run) return;
			const idx = run.currentStepIndex;
			patchStep(runId, idx, {
				thinking: addCallStats(
					run.steps[idx]?.thinking ?? null,
					stats,
					turnKinds.get(runId) ?? null
				)
			});
		},
		onContextManaged: (info: ContextManagedInfo) => {
			const run = liveRun(runId);
			if (!run) return;
			const idx = run.currentStepIndex;
			patchStep(runId, idx, {
				thinking: addContextEvent(run.steps[idx]?.thinking ?? null, info)
			});
		},
		onReasoning: (reasoning: string) => {
			const run = liveRun(runId);
			if (!run) return;
			const idx = run.currentStepIndex;
			const prev = run.steps[idx]?.reasoning ?? '';
			// One step is many model calls; separate them so the disclosure
			// reads as a sequence of thoughts rather than one run-on block.
			patchStep(runId, idx, { reasoning: prev ? `${prev}\n\n---\n\n${reasoning}` : reasoning });
		}
	};
}

function buildStreamCallbacks(runId: number, stepIndex: number) {
	return {
		onAssistantDelta: (full: string) => patchStep(runId, stepIndex, { streaming: full }),
		onSubtaskUpdate: (call: ResolvedToolCall, subtask: SubtaskState) => {
			const step = liveRun(runId)?.steps[stepIndex];
			if (!step) return;
			patchStep(runId, stepIndex, {
				searchSteps: step.searchSteps.map((s) => (s.id === call.id ? { ...s, subtask } : s))
			});
		},
		onToolStart: (call: ResolvedToolCall) => {
			const step = liveRun(runId)?.steps[stepIndex];
			if (!step) return;
			patchStep(runId, stepIndex, {
				searchSteps: [...step.searchSteps, newRunningStep(call)]
			});
		},
		onToolEnd: (
			call: ResolvedToolCall,
			result: string,
			thumbDataUrl?: string,
			artifacts?: Artifact[],
			lintIssues?: LintIssue[]
		) => {
			const step = liveRun(runId)?.steps[stepIndex];
			if (!step) return;
			patchStep(runId, stepIndex, {
				searchSteps: markStepDone(
					step.searchSteps,
					call,
					result,
					thumbDataUrl,
					artifacts,
					lintIssues
				)
			});
		}
	};
}

/**
 * The run-scoped capabilities a pipeline executes against — never the
 * runner's module state. `onSettled` owns the post-pipeline transition: it
 * starts the queued runs that now may start, and the run view moves to the
 * first of them; otherwise the shown run stays on its terminal state so the
 * user can read the result and dismiss it via Close (clearCurrentRun).
 */
function buildRunContext(
	job: JobWithSteps,
	runId: number,
	abort: AbortController,
	trigger: RunTrigger,
	outcome: RunOutcome = { status: null, result: undefined }
): JobRunContext {
	return {
		job,
		runId,
		abort,
		trigger,
		runJobTurn: (opts) => runJobTurn(job, runId, abort, opts),
		patchStep: (stepIndex, patch) => patchStep(runId, stepIndex, patch),
		buildStreamCallbacks: (stepIndex) => buildStreamCallbacks(runId, stepIndex),
		setCurrentStepIndex: (stepIndex) => {
			updateRun(runId, (r) => ({ ...r, currentStepIndex: stepIndex }));
		},
		liveStepIndex: () => liveRun(runId)?.currentStepIndex ?? 0,
		stepAuthored: (stepIndex) => liveRun(runId)?.steps[stepIndex]?.promptAuthored ?? '',
		isLive: () => liveRun(runId) !== undefined,
		contextSize: () => jobDescriptor(job).contextSize,
		visionSupported: () => jobDescriptor(job).vision,
		describeModel,
		finalizeRun: (status, error) => {
			outcome.status = status;
			finalizeRun(runId, job.id, status, error);
			void reflectOnRun(job, runId, status, error);
		},
		onSettled: () => {
			aborts.delete(runId);
			admitted.delete(runId);
			releaseSandbox(jobSandboxId(runId));
			forgetWorkingDir(jobSandboxId(runId));
			// A run the view isn't showing has nothing left to show; its
			// result is in the run history.
			if (focusedId !== runId) runs = runs.filter((r) => r.id !== runId);
			if (pending.length > 0) queueMicrotask(drain);
		},
		startChainedRun: (jobId) => enqueue(jobId, 'chained'),
		cancelRun: async (otherRunId, otherJobId) => {
			if (isRunRunning(otherRunId)) cancel(otherRunId);
			else if (removeQueuedRun(otherRunId)) {
				await markRunFinished(otherRunId, otherJobId, 'cancelled', Date.now(), null);
			}
		},
		setResult: async (value) => {
			await setRunResult(runId, value);
			outcome.result = value;
		}
	};
}

/** How a run ended and what it stored, as its pipeline reported them. */
interface RunOutcome {
	status: RunStatus | null;
	result: unknown;
}

async function runPipeline(queued: QueuedRun, abort: AbortController): Promise<void> {
	const { job, runId, trigger } = queued;
	const outcome: RunOutcome = { status: null, result: undefined };
	const ctx = buildRunContext(job, runId, abort, trigger, outcome);
	const def = getJobType(job.job_type);
	if (def) {
		await def.runPipeline(ctx);
		await saveResultsToNotebook(job, runId, outcome);
		return;
	}
	// Unknown type: enqueue() guards against this, but fail honestly rather
	// than silently doing nothing if a foreign DB row slips through.
	finalizeRun(runId, job.id, 'failed', `Job type "${job.job_type}" is not registered.`);
	ctx.onSettled();
}

/**
 * A successful run's results in a notebook, when its job asks for that
 * (`notebook_output`, see notebookOutput.ts): a new notebook, or the one the
 * job keeps up to date. It runs after the run has finished, so a failure
 * here is told in a toast and never fails the run.
 */
async function saveResultsToNotebook(
	job: JobWithSteps,
	runId: number,
	outcome: RunOutcome
): Promise<void> {
	const def = getJobType(job.job_type);
	if (outcome.status !== 'succeeded' || outcome.result === undefined || !def?.notebookCards) return;
	const settings = getSettings();
	if (!settings.notebooksTab || settings.leanMode) return;
	const out = await import('#lib/agent/jobs/notebookOutput.ts');
	if (out.readNotebookOutput(job.type_config) === 'off') return;
	const { showToast } = await import('#lib/stores/toasts.svelte.ts');
	try {
		const saved = await out.saveRunResults({
			job,
			runId,
			result: outcome.result,
			cards: def.notebookCards,
			update: def.notebookUpdate,
			finishedAt: new Date()
		});
		if (!saved) return;
		const id = saved.notebook.id;
		const nb = await import('#lib/stores/notebooks.svelte.ts');
		nb.emitNotebookChanged(id, []);
		showToast(saved.message, {
			kind: 'success',
			actionLabel: 'Open',
			onAction: () => {
				void import('#lib/stores/activeTab.svelte.ts').then(({ setActiveTab }) => {
					setActiveTab('notebooks');
					void nb.openNotebook(id);
				});
			}
		});
	} catch (e) {
		console.warn('Could not save the run to a notebook:', errMessage(e));
		showToast(`Saving ${job.name}'s results to a notebook failed: ${errMessage(e)}`, {
			kind: 'error'
		});
	}
}

function finalizeRun(runId: number, jobId: number, status: RunStatus, error: string | null): void {
	const finishedAt = Date.now();
	// A tool cut short by a cancel or a failure never reports its end: close
	// it, or the run view spins on it after the run is over.
	updateRun(runId, (r) => ({
		...r,
		status,
		error,
		finishedAt,
		steps: r.steps.map((s) => ({ ...s, searchSteps: markStepsStopped(s.searchSteps) }))
	}));
	void markRunFinished(runId, jobId, status as JobRunStatus, finishedAt, error);
}

/** A Home card's job gives way to chat and Code on its lane; every other job doesn't. */
function slotPriority(job: JobWithSteps): 'foreground' | 'background' {
	return getJobType(job.job_type)?.background ? 'background' : 'foreground';
}

function runSource(job: JobWithSteps, runId: number): string {
	return `job "${job.name}", run ${runId}`;
}

/**
 * After a run, when Settings → Feedback → Model feedback on tools is on: one
 * turn on the job's model that reviews the run's tool calls and reports what
 * got in the way (see `harnessFeedback/reflection.ts`). Not after a cancelled
 * run, which the user stopped, nor one that made no calls. Nobody waits on it,
 * so a failure is only logged.
 */
async function reflectOnRun(
	job: JobWithSteps,
	runId: number,
	status: RunStatus,
	error: string | null
): Promise<void> {
	const trace = takeRunTrace(runId);
	if (!trace || status === 'cancelled' || !getSettings().agentFeedbackEnabled) return;
	const backend = jobBackendOverride(job);
	const userMessage = reflectionPrompt(
		{
			jobName: job.name,
			jobType: job.job_type,
			goal: job.description || job.steps[0]?.prompt || '',
			status,
			error
		},
		trace
	);
	try {
		await withInferenceSlot(
			{
				consumer: { kind: 'job', jobName: `${job.name} (tool feedback)` },
				backend,
				priority: slotPriority(job)
			},
			(slot) =>
				runEphemeralTurn({
					...jobTurnPolicy(job),
					slot,
					systemPrompt: REFLECTION_SYSTEM_PROMPT,
					userMessage,
					workingDir: null,
					contextSize: jobDescriptor(job).contextSize,
					backend,
					// haruspex_feedback alone; `feedback` lets the allowlist grant it.
					toolAllowlist: [FEEDBACK_TOOL],
					maxIterations: 4,
					feedback: {
						source: runSource(job, runId),
						origin: 'reflection',
						trace: (tool) => reportTrace(trace, tool)
					}
				})
		);
	} catch (e) {
		console.warn('tool feedback: the reflection after a job run failed', errMessage(e));
	}
}

export function cancel(runId: number): void {
	if (coreRuns.has(runId)) {
		cancelInCore(runId);
		return;
	}
	if (!isRunRunning(runId)) return;
	aborts.get(runId)?.abort();
}

// ── Runs `haruspex-core` owns ───────────────────────────────────────────
//
// The core runs them and writes their steps to the database; this window
// shows them beside its own. `CoreJobRunsDriver` (stores/jobs/coreDriver.ts)
// feeds the two functions below from the core's events.

/** Per core run, the number of its latest database read still in flight. */
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const coreReads = new Map<number, number>();

/** Hold `next` in `runs`, as `startRun` holds a run of this window's. */
function holdCoreRun(next: RunState): void {
	if (liveRun(next.id)) {
		runs = runs.map((r) => (r.id === next.id ? next : r));
		return;
	}
	// The run view moves to a new run unless it is showing one still going.
	const shown = getCurrentRun();
	if (shown && isActive(shown)) {
		runs = [...runs, next];
	} else {
		runs = [...runs.filter((r) => r.id !== shown?.id || admitted.has(r.id)), next];
		focusedId = next.id;
	}
}

/**
 * Read a core run back from the database and show it. `live` is the progress
 * line of the event that prompted the read, and `checklist` its checklist. A run that has ended stays only
 * while the run view shows it; its result is in the run history. One that
 * ended before this window ever showed it is left there too, unless
 * `showIfOver` asks for it.
 */
async function refreshCoreRun(
	runId: number,
	live: string | null = null,
	showIfOver = false,
	checklist: readonly ChecklistEntry[] | null = null
): Promise<void> {
	// Two events close together start two reads; only the later one may land.
	const seq = (coreReads.get(runId) ?? 0) + 1;
	coreReads.set(runId, seq);
	const stored = await getJobRun(runId);
	if (coreReads.get(runId) !== seq) return;
	coreReads.delete(runId);
	if (!stored) {
		// Deleted under us: nothing left to show.
		forgetCoreRun(runId);
		return;
	}
	if (stored.status === 'queued') return;
	const settled = isSettledStatus(stored.status);
	if (settled && !liveRun(runId) && !showIfOver) {
		coreRuns.delete(runId);
		return;
	}
	corePending = corePending.filter((q) => q.runId !== runId);
	holdCoreRun(coreRunState(stored, coreJob(stored.job_id), stepStatsFromWire, live, checklist));
	if (settled && focusedId !== runId) forgetCoreRun(runId);
}

/** A job's name and type, for a core run's state, from the loaded job list. */
function coreJob(jobId: number): { name: string; jobType: JobType } {
	const job = getJobs().find((j) => j.id === jobId);
	// `coreRunState` names a job it has no name for by its id.
	return { name: job?.name ?? '', jobType: job?.job_type ?? 'research' };
}

/** Stop holding a core run: it is gone, or over and not the one in view. */
function forgetCoreRun(runId: number): void {
	runs = runs.filter((r) => r.id !== runId);
	coreRuns.delete(runId);
}

/**
 * The core's queued and running runs, as it lists them: on start, after a
 * run is queued or ends, and after a gap in its events. Runs of this
 * window's own runner are left alone.
 */
export function syncCoreActiveRuns(active: ActiveJobRun[]): void {
	const jobs = getJobs();
	const listed = active.map((a) => a.runId);
	for (const runId of listed) coreRuns.add(runId);
	corePending = active
		// A list read before the run started may arrive after its first event.
		.filter((a) => a.status === 'queued' && !liveRun(a.runId))
		.map((a) => ({
			runId: a.runId,
			jobId: a.jobId,
			jobName: jobs.find((j) => j.id === a.jobId)?.name ?? `Job #${a.jobId}`,
			trigger: a.trigger as RunTrigger
		}));
	// A running run this window isn't showing yet, and a run it shows as
	// going that the core no longer lists (its last event was missed).
	const stale = runs.filter((r) => coreRuns.has(r.id) && isActive(r) && !listed.includes(r.id));
	const unseen = active.filter((a) => a.status === 'running' && !liveRun(a.runId));
	for (const runId of [...stale.map((r) => r.id), ...unseen.map((a) => a.runId)]) {
		void refreshCoreRun(runId).catch((e: unknown) =>
			console.warn(`Run ${runId} could not be shown:`, errMessage(e))
		);
	}
}

/** One `jobProgress` event from the core. */
export function applyCoreJobProgress(ev: Extract<CoreEvent, { type: 'jobProgress' }>): void {
	coreRuns.add(ev.run_id);
	// The job's run history gains a row when a run is queued, and that row
	// changes when the run ends.
	if (ev.status === 'queued' || isSettledStatus(ev.status)) void loadRunsForJob(ev.job_id);
	// A queued run shows in the queue, from the core's own list.
	if (ev.status === 'queued') return;
	void refreshCoreRun(ev.run_id, ev.detail ?? null, false, ev.checklist ?? null).catch(
		(e: unknown) => console.warn(`Run ${ev.run_id} could not be shown:`, errMessage(e))
	);
	if (ev.status === 'succeeded') {
		void showCoreNotebookSave(ev.run_id).catch((e: unknown) =>
			console.warn(`Run ${ev.run_id}'s notebook notice failed:`, errMessage(e))
		);
	}
}

/** The core runs whose notebook notice this window has shown. */
const coreResultsSaved = new SvelteSet<number>();

/** What the core's runner says it saved, in a run's result (`savedToNotebook`). */
interface CoreNotebookSave {
	notebookId?: string;
	message?: string;
	error?: string;
}

/**
 * The notice for a core run whose results the core saved to a notebook (it
 * saves them itself, so a run that ends with the window closed is saved
 * too): what `saveResultsToNotebook` shows for a run of this window.
 */
async function showCoreNotebookSave(runId: number): Promise<void> {
	if (!isTauriRuntime() || coreResultsSaved.has(runId)) return;
	coreResultsSaved.add(runId);
	const stored = await getJobRun(runId);
	if (stored?.status !== 'succeeded' || !stored.result_json) return;
	let saved: CoreNotebookSave | undefined;
	try {
		saved = (JSON.parse(stored.result_json) as { savedToNotebook?: CoreNotebookSave })
			.savedToNotebook;
	} catch {
		return;
	}
	if (!saved) return;
	const { showToast } = await import('#lib/stores/toasts.svelte.ts');
	if (saved.error) {
		showToast(saved.error, { kind: 'error' });
		return;
	}
	const id = saved.notebookId;
	if (!id || !saved.message) return;
	showToast(saved.message, {
		kind: 'success',
		actionLabel: 'Open',
		onAction: () => {
			void Promise.all([
				import('#lib/stores/activeTab.svelte.ts'),
				import('#lib/stores/notebooks.svelte.ts')
			]).then(([{ setActiveTab }, nb]) => {
				setActiveTab('notebooks');
				void nb.openNotebook(id);
			});
		}
	});
}
