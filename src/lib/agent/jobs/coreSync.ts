/**
 * A run `haruspex-core` owns, as the Jobs and Home UI shows it. The core
 * writes a run's steps to the database as it goes, so the live state is the
 * stored run read back, plus the line of progress the last event carried.
 */
import type { JobRunStep, JobRunWithSteps, StepStats } from '#lib/stores/jobRuns.svelte.ts';
import type { ChecklistEntry } from '#lib/ipc/gen/ChecklistEntry.ts';
import type { JobType } from '#lib/stores/jobs.svelte.ts';
// Types only: the runner imports this module, not the other way round.
import type {
	RunState,
	RunStatus,
	RunStepState,
	StepChecklistEntry,
	StepStatus,
	StepThinkingStats
} from '#lib/agent/jobs/runner.svelte.ts';

/** Reads a step's stored stats into the shape a live step carries. */
export type StatsReader = (stats: StepStats | null) => StepThinkingStats | null;

function runStatus(status: string): RunStatus {
	if (status === 'succeeded' || status === 'cancelled' || status === 'needs_input') return status;
	// A run cut off by a restart never finished: it reads as failed.
	if (status === 'failed' || status === 'interrupted') return 'failed';
	return 'running';
}

function stepStatus(status: string): StepStatus {
	if (
		status === 'running' ||
		status === 'succeeded' ||
		status === 'failed' ||
		status === 'cancelled'
	) {
		return status;
	}
	return 'pending';
}

const CHECKLIST_STATUSES: ReadonlySet<string> = new Set(['todo', 'running', 'done', 'blocked']);

/** A checklist from the core, as a step shows it; an entry it can't place shows as to do. */
function checklistOf(entries: readonly ChecklistEntry[]): StepChecklistEntry[] {
	return entries.map((e) => ({
		label: e.label,
		status: CHECKLIST_STATUSES.has(e.status) ? (e.status as StepChecklistEntry['status']) : 'todo',
		...(e.detail ? { detail: e.detail } : {})
	}));
}

function stepState(
	step: JobRunStep,
	index: number,
	readStats: StatsReader,
	live: string | null,
	checklist: readonly ChecklistEntry[] | null
): RunStepState {
	const status = stepStatus(step.status);
	return {
		index,
		promptAuthored: step.prompt_authored,
		promptRendered: step.prompt_rendered || step.prompt_authored,
		deepResearch: false,
		description: null,
		// Like the progress line, only the running step's: it isn't stored.
		checklist: status === 'running' && checklist ? checklistOf(checklist) : null,
		status,
		// A running step shows its progress line, or the text its turn streams.
		streaming: status === 'running' ? (live ?? '') : '',
		output: step.output ?? '',
		reasoning: '',
		usage: null,
		thinking: readStats(step.stats),
		error: step.error,
		searchSteps: [],
		sizeWarning: null,
		startedAt: step.started_at,
		finishedAt: step.finished_at
	};
}

/** The step in flight: the one running, else the last one that started. */
function currentStepIndex(steps: RunStepState[]): number {
	const running = steps.findIndex((s) => s.status === 'running');
	if (running >= 0) return running;
	const started = steps.findLastIndex((s) => s.status !== 'pending');
	return Math.max(started, 0);
}

/**
 * The run view's state for a stored run. `live` is the progress line of the
 * event that prompted the read, and `checklist` its live checklist (the
 * coding loop's items), both shown on the running step.
 */
export function coreRunState(
	run: JobRunWithSteps,
	job: { name: string; jobType: JobType },
	readStats: StatsReader,
	live: string | null = null,
	checklist: readonly ChecklistEntry[] | null = null
): RunState {
	const steps = run.steps.map((step, index) => stepState(step, index, readStats, live, checklist));
	return {
		id: run.id,
		jobId: run.job_id,
		jobName: job.name || `Job #${run.job_id}`,
		jobType: job.jobType,
		contextSize: run.context_size ?? 0,
		environment: {
			modelId: run.model_id,
			modelThinking: run.model_thinking,
			modelEffort: run.model_effort,
			contextSize: run.context_size
		},
		steps,
		currentStepIndex: currentStepIndex(steps),
		status: runStatus(run.status),
		error: run.error,
		waitingForSlot: false,
		startedAt: run.started_at ?? run.queued_at,
		finishedAt: run.finished_at
	};
}
