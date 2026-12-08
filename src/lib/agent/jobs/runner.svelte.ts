/**
 * The window's view of job runs. `haruspex-core` runs every job: it queues,
 * starts, cancels and records runs, and holds the machine awake for them.
 * This module keeps the reactive RunStates the UI subscribes to
 * (getCurrentRun, getActiveRuns, the queue), read back from the core's
 * events and the database, and passes the user's Run now and Cancel to it.
 *
 * The Jobs tab's **One run at a time** is a setting the core reads when it
 * decides whether a queued run may start.
 */

import { SvelteSet } from 'svelte/reactivity';
import type { ActiveJobRun } from '#lib/ipc/gen/ActiveJobRun.ts';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import type { ChecklistEntry } from '#lib/ipc/gen/ChecklistEntry.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { coreRunState } from '#lib/agent/jobs/coreSync.ts';
import { JobTurnText, type JobTurnEvent } from '#lib/agent/jobs/coreStream.ts';
import { isSettledStatus } from '#lib/agent/jobs/rustBridge.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import { getJobs, type JobType } from '#lib/stores/jobs.svelte.ts';
import type { SearchStep } from '#lib/agent/turnTypes.ts';
import { getLiveSettings, updateSettings } from '#lib/stores/settings.ts';
import { getJobRun, loadRunsForJob, type StepStats } from '#lib/stores/jobRuns.svelte.ts';
import { logDebug } from '#lib/debugLog.ts';
import { errMessage } from '#lib/utils/error.ts';

export type RunStatus = 'running' | 'succeeded' | 'failed' | 'cancelled' | 'needs_input';
export type StepStatus = 'pending' | 'running' | 'succeeded' | 'failed' | 'cancelled';

/**
 * What a run executes under, as the stats card reports it.
 *
 * The core resolves it at run start and stores it with the run, because the job's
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

/** One turn kind's share of a step. */
export interface KindThinkingStats {
	calls: number;
	totalTokens: number;
	reasoningTokens: number;
	reasoningMs: number;
	totalMs: number;
}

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

export interface PendingQueueEntry {
	runId: number;
	jobId: number;
	jobName: string;
	trigger: RunTrigger;
}

/**
 * Every run this window holds that hasn't settled, plus the focused run
 * after it ends, so the run view can show its result until Close.
 */
let runs = $state<RunState[]>([]);
/** The run the Jobs tab's run view follows. See `getCurrentRun`. */
let focusedId = $state<number | null>(null);
/** The runs waiting in `haruspex-core`'s queue, as it last listed them. */
let pending = $state<PendingQueueEntry[]>([]);

function liveRun(runId: number): RunState | undefined {
	return runs.find((r) => r.id === runId);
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
 * Every run this window holds: the ones going now, the run view's finished
 * one, and any that just ended and are still settling. Oldest first.
 */
export function getHeldRuns(): RunState[] {
	return runs;
}

/** A run this window holds: one going now, or the run view's finished one. */
export function getRun(runId: number): RunState | null {
	return liveRun(runId) ?? null;
}

/** A job's run that is going now, or null. */
export function getActiveRunForJob(jobId: number): RunState | null {
	return runs.find((r) => r.jobId === jobId && isActive(r)) ?? null;
}

/** Show `runId` in the run view, when it is a run this window holds. */
export function focusRun(runId: number): void {
	if (liveRun(runId)) focusedId = runId;
}

/** The runs waiting to start in `haruspex-core`'s queue. */
export function getPendingQueue(): PendingQueueEntry[] {
	return pending;
}

export function getQueueDepth(): number {
	return pending.length;
}

/**
 * Take a queued run out of the queue, so it never starts. True when it was
 * queued. Deleting a queued run's row must come through here, so the core
 * cancels it before its row goes.
 */
export function removeQueuedRun(runId: number): boolean {
	return dropPending((q) => q.runId === runId) > 0;
}

/** Take every queued run of a job out of the queue. How many went. */
export function removeQueuedRunsForJob(jobId: number): number {
	return dropPending((q) => q.jobId === jobId);
}

/**
 * Take the matching runs out of `haruspex-core`'s queue: cancelled there, so
 * they never start, and off the list here at once. How many went.
 */
function dropPending(match: (q: PendingQueueEntry) => boolean): number {
	const gone = pending.filter(match);
	if (gone.length === 0) return 0;
	pending = pending.filter((q) => !match(q));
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
	if (shown) runs = runs.filter((r) => r.id !== shown.id);
	focusedId = getActiveRuns().find((r) => r.id !== shown?.id)?.id ?? null;
}

/** Jobs tab → One run at a time: no run starts beside another while it's on. */
export function getOneRunAtATime(): boolean {
	return getLiveSettings().jobsOneAtATime;
}

export function setOneRunAtATime(on: boolean): void {
	updateSettings({ jobsOneAtATime: on });
}

/**
 * How a run was started.
 *
 * `chained` is a run another run started — today, a coding run that a
 * guided-planning run handed off to. It is unattended like `scheduled`, but it
 * is allowed to start, because the pipeline it reaches has been made
 * non-interactive for exactly this case.
 *
 * 'email': Research by email's inbox watcher saw a request arrive.
 * 'github': GitHub requests' poll saw an issue change.
 */
export type RunTrigger = 'manual' | 'scheduled' | 'chained' | 'email' | 'github';

/**
 * Start a run of a job. `haruspex-core` checks, queues and runs it; this
 * window only shows it. Null when the core refused (an unknown job, lean
 * mode pauses the type, the job has no steps).
 */
export async function enqueue(
	jobId: number,
	trigger: RunTrigger = 'manual'
): Promise<number | null> {
	let runId: number;
	try {
		runId = await rpc.jobs_run_now({ jobId, trigger });
	} catch (e) {
		logDebug('jobs', 'enqueue failed: the core refused the run', {
			jobId,
			trigger,
			error: errMessage(e)
		});
		return null;
	}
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

/** Stop a run, running or queued. The core settles it and says so in an event. */
export function cancel(runId: number): void {
	cancelInCore(runId);
}

// ── Following the core's runs ───────────────────────────────────────────
//
// The core runs them and writes their steps to the database; this window
// shows them. `CoreJobRunsDriver` (stores/jobs/coreDriver.ts) feeds the two
// exported functions below from the core's events.

/** Per run, the number of its latest database read still in flight. */
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const coreReads = new Map<number, number>();

/** Hold `next` in `runs`. */
function holdRun(next: RunState): void {
	if (liveRun(next.id)) {
		runs = runs.map((r) => (r.id === next.id ? next : r));
		return;
	}
	// The run view moves to a new run unless it is showing one still going.
	const shown = getCurrentRun();
	if (shown && isActive(shown)) {
		runs = [...runs, next];
	} else {
		runs = [...runs.filter((r) => r.id !== shown?.id), next];
		focusedId = next.id;
	}
}

/**
 * Read a run back from the database and show it. `live` is the progress
 * line of the event that prompted the read, and `checklist` its checklist.
 * A run that has ended stays only while the run view shows it; its result is
 * in the run history. One that ended before this window ever showed it is
 * left there too, unless `showIfOver` asks for it.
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
		forgetRun(runId);
		return;
	}
	if (stored.status === 'queued') return;
	const settled = isSettledStatus(stored.status);
	if (settled && !liveRun(runId) && !showIfOver) return;
	pending = pending.filter((q) => q.runId !== runId);
	holdRun(coreRunState(stored, coreJob(stored.job_id), stepStatsFromWire, live, checklist));
	if (settled && focusedId !== runId) forgetRun(runId);
}

/** A job's name and type, for a run's state, from the loaded job list. */
function coreJob(jobId: number): { name: string; jobType: JobType } {
	const job = getJobs().find((j) => j.id === jobId);
	// `coreRunState` names a job it has no name for by its id.
	return { name: job?.name ?? '', jobType: job?.job_type ?? 'research' };
}

/** Stop holding a run: it is gone, or over and not the one in view. */
function forgetRun(runId: number): void {
	runs = runs.filter((r) => r.id !== runId);
}

/**
 * The core's queued and running runs, as it lists them: on start, after a
 * run is queued or ends, and after a gap in its events.
 */
export function syncCoreActiveRuns(active: ActiveJobRun[]): void {
	const jobs = getJobs();
	const listed = active.map((a) => a.runId);
	pending = active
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
	const stale = runs.filter((r) => isActive(r) && !listed.includes(r.id));
	const unseen = active.filter((a) => a.status === 'running' && !liveRun(a.runId));
	for (const runId of [...stale.map((r) => r.id), ...unseen.map((a) => a.runId)]) {
		void refreshCoreRun(runId).catch((e: unknown) =>
			console.warn(`Run ${runId} could not be shown:`, errMessage(e))
		);
	}
}

/** The text each run's model turn is streaming. */
const turnText = new JobTurnText();
/** Per run, the progress line its last event carried. */
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const progressLines = new Map<number, string | null>();

/**
 * The running step's live line for a progress event: a new progress line
 * replaces the streamed text (the pipeline moved on), and an event that
 * repeats the line (a checklist update) leaves the text in place.
 */
function liveLine(ev: Extract<CoreEvent, { type: 'jobProgress' }>): string | null {
	const detail = ev.detail ?? null;
	if (isSettledStatus(ev.status)) {
		turnText.forget(ev.run_id);
		progressLines.delete(ev.run_id);
		return detail;
	}
	if (progressLines.get(ev.run_id) !== detail) {
		progressLines.set(ev.run_id, detail);
		turnText.clear(ev.run_id);
		return detail;
	}
	return turnText.text(ev.run_id) || detail;
}

/** One `jobProgress` event from the core. */
export function applyCoreJobProgress(ev: Extract<CoreEvent, { type: 'jobProgress' }>): void {
	// The job's run history gains a row when a run is queued, and that row
	// changes when the run ends.
	if (ev.status === 'queued' || isSettledStatus(ev.status)) void loadRunsForJob(ev.job_id);
	// A queued run shows in the queue, from the core's own list.
	if (ev.status === 'queued') return;
	void refreshCoreRun(ev.run_id, liveLine(ev), false, ev.checklist ?? null).catch((e: unknown) =>
		console.warn(`Run ${ev.run_id} could not be shown:`, errMessage(e))
	);
	if (ev.status === 'succeeded') {
		void showCoreNotebookSave(ev.run_id).catch((e: unknown) =>
			console.warn(`Run ${ev.run_id}'s notebook notice failed:`, errMessage(e))
		);
	}
}

/**
 * One event of a job run's model turn: its streamed text shows on the
 * running step, in place of the progress line, as the window's own runner
 * showed it.
 */
export function applyCoreJobTurn(ev: JobTurnEvent): void {
	const shown = turnText.apply(ev);
	if (!shown) return;
	const run = liveRun(shown.runId);
	if (!run || run.status !== 'running') return;
	const step = run.steps.findIndex((s) => s.status === 'running');
	if (step < 0 || run.steps[step].streaming === shown.text) return;
	const steps = run.steps.map((s, i) => (i === step ? { ...s, streaming: shown.text } : s));
	runs = runs.map((r) => (r.id === run.id ? { ...run, steps } : r));
}

/** The runs whose notebook notice this window has shown. */
const coreResultsSaved = new SvelteSet<number>();

/** What the core's runner says it saved, in a run's result (`savedToNotebook`). */
interface CoreNotebookSave {
	notebookId?: string;
	message?: string;
	error?: string;
}

/**
 * The notice for a run whose results the core saved to a notebook (it saves
 * them itself, so a run that ends with the window closed is saved too).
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
