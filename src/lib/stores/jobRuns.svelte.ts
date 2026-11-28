import { logDebug } from '#lib/debugLog.ts';
import { dbMutate, dbQuery } from '#lib/stores/dbCall.ts';

export type JobRunStatus =
	| 'queued'
	| 'running'
	| 'succeeded'
	| 'failed'
	| 'cancelled'
	| 'interrupted'
	// Parked mid-run waiting on user input (guided_planning with no live user);
	// resumes when the user answers. See the guided_planning runner.
	| 'needs_input';

export type JobRunStepStatus =
	'pending' | 'running' | 'succeeded' | 'failed' | 'skipped' | 'cancelled';

export interface JobRunSummary {
	id: number;
	job_id: number;
	status: JobRunStatus;
	trigger: 'manual' | 'scheduled' | 'chained' | 'email' | 'github';
	queued_at: number;
	started_at: number | null;
	finished_at: number | null;
	error: string | null;
	/**
	 * Serialized guided_planning resume state (stage, milestone, approved
	 * outline). null for non-guided runs. Mirrors job_runs.planning_state.
	 */
	planning_state: string | null;
	/**
	 * What the run executed under, captured at start. Recorded per run rather
	 * than read off the job at display time: a job's model or reasoning
	 * settings can be edited afterwards, and a token table labelled with the
	 * wrong model is worse than one with no label. All null for runs that
	 * predate the recording.
	 */
	model_id: string | null;
	model_thinking: boolean | null;
	model_effort: string | null;
	context_size: number | null;
	/**
	 * What the run gave `ctx.setResult`, as JSON: a Home card job's `{ items }`,
	 * or an audit's findings. Null for a type that stores none.
	 */
	result_json: string | null;
}

/**
 * Token and timing totals for one finished step, as stored. Snake_case to
 * match the Rust `StepStats` wire shape verbatim.
 *
 * `tokens_prompt` is tokens *processed*: a step is many independent turns and
 * each re-sends its own prompt, so this counts re-sends by design. It is not
 * context size — `peak_prompt_tokens` is what compares against the window.
 */
export interface StepStats {
	tokens_prompt: number;
	tokens_completion: number;
	tokens_reasoning: number;
	/** Whether the reasoning figure came from the backend or was estimated. */
	tokens_reasoning_exact: boolean;
	peak_prompt_tokens: number;
	model_calls: number;
	reasoning_ms: number;
	total_ms: number;
	/**
	 * The same totals split by turn kind, as JSON, or null for a step recorded
	 * before the split existed — which is different from a step whose turns
	 * were all one kind. See `TurnKindStats`.
	 */
	turn_stats: string | null;
	/** Times the step's context was trimmed or fitted; 0 or absent when never. */
	trim_events?: number;
	/** The worst of those: 'trim', 'fit' or 'forced'; null when there were none. */
	pressure_max?: 'trim' | 'fit' | 'forced' | null;
}

/** One turn kind's share of a step. Parsed out of `StepStats.turn_stats`. */
export interface TurnKindStats {
	calls: number;
	tokens_completion: number;
	tokens_reasoning: number;
	reasoning_ms: number;
	total_ms: number;
}

export interface JobRunStep {
	id: number;
	run_id: number;
	ordering: number;
	prompt_authored: string;
	prompt_rendered: string;
	status: JobRunStepStatus;
	output: string | null;
	started_at: number | null;
	finished_at: number | null;
	error: string | null;
	/**
	 * null for a step that ran no model calls, was interrupted, or predates
	 * token accounting. Deliberately distinct from a row of zeros: "not
	 * recorded" and "spent nothing" read very differently in a stats table.
	 */
	stats: StepStats | null;
}

export interface JobRunWithSteps extends JobRunSummary {
	steps: JobRunStep[];
}

// Per-job cache so the right-pane history list stays reactive without
// re-querying on every render. Refreshed whenever a run transitions.
const runsByJob = $state<Record<number, JobRunSummary[]>>({});

export function getRunsForJob(jobId: number): JobRunSummary[] {
	return runsByJob[jobId] ?? [];
}

export async function loadRunsForJob(jobId: number): Promise<void> {
	runsByJob[jobId] = await dbQuery<JobRunSummary[]>({
		cmd: 'db_list_job_runs',
		args: { jobId },
		fallback: [],
		onError: 'loadRunsForJob failed',
		ctx: { jobId }
	});
}

export function getJobRun(runId: number): Promise<JobRunWithSteps | null> {
	return dbQuery<JobRunWithSteps | null>({
		cmd: 'db_get_job_run',
		args: { runId },
		fallback: null,
		onError: 'getJobRun failed',
		ctx: { runId }
	});
}

export function createJobRun(
	jobId: number,
	trigger: 'manual' | 'scheduled' | 'chained' | 'email' | 'github',
	stepPrompts: string[]
): Promise<number | null> {
	return dbQuery<number | null>({
		cmd: 'db_create_job_run',
		args: { jobId, trigger, stepPrompts },
		fallback: null,
		onError: 'createJobRun failed',
		ctx: { jobId },
		// Fire-and-forget refresh — the caller gets the id without waiting.
		onSuccess: () => {
			void loadRunsForJob(jobId);
		}
	});
}

export function deleteJobRun(jobId: number, runId: number): Promise<boolean> {
	return dbMutate({
		cmd: 'db_delete_job_run',
		args: { runId },
		onError: 'deleteJobRun failed',
		ctx: { jobId, runId },
		onSuccess: () => {
			runsByJob[jobId] = (runsByJob[jobId] ?? []).filter((r) => r.id !== runId);
		}
	});
}

export function deleteAllJobRuns(jobId: number): Promise<boolean> {
	return dbMutate({
		cmd: 'db_delete_all_job_runs',
		args: { jobId },
		onError: 'deleteAllJobRuns failed',
		ctx: { jobId },
		onSuccess: () => {
			runsByJob[jobId] = [];
		}
	});
}

export async function markRunStarted(runId: number, startedAt: number): Promise<void> {
	await dbMutate({
		cmd: 'db_mark_run_started',
		args: { runId, startedAt },
		onError: 'markRunStarted failed',
		ctx: { runId }
	});
}

/** Record the model/reasoning/context a run executes under. Called at start. */
export async function setRunEnvironment(
	runId: number,
	env: {
		modelId: string | null;
		modelThinking: boolean | null;
		modelEffort: string | null;
		contextSize: number | null;
	}
): Promise<void> {
	await dbMutate({
		cmd: 'db_set_run_environment',
		args: {
			runId,
			modelId: env.modelId,
			modelThinking: env.modelThinking,
			modelEffort: env.modelEffort,
			contextSize: env.contextSize
		},
		onError: 'setRunEnvironment failed',
		ctx: { runId }
	});
}

/**
 * Store a run's result. Awaited before the run is marked finished, whose
 * reload of the run list is what Home reads.
 */
export function setRunResult(runId: number, value: unknown): Promise<boolean> {
	return dbMutate({
		cmd: 'db_job_runs_set_result',
		args: { runId, json: JSON.stringify(value) },
		onError: 'setRunResult failed',
		ctx: { runId }
	});
}

export async function markRunFinished(
	runId: number,
	jobId: number,
	status: JobRunStatus,
	finishedAt: number,
	error: string | null
): Promise<void> {
	// Reload regardless of success so a failed status write still refreshes the
	// list off whatever the DB now holds.
	await dbMutate({
		cmd: 'db_mark_run_finished',
		args: { runId, status, finishedAt, error },
		onError: 'markRunFinished failed',
		ctx: { runId }
	});
	void loadRunsForJob(jobId);
}

export async function markRunStepStarted(
	runId: number,
	ordering: number,
	startedAt: number,
	promptRendered: string
): Promise<void> {
	await dbMutate({
		cmd: 'db_mark_run_step_started',
		args: { runId, ordering, startedAt, promptRendered },
		onError: 'markRunStepStarted failed',
		ctx: { runId, ordering }
	});
}

/**
 * Sweep run rows orphaned by the previous session — anything stuck at
 * 'queued' or 'running' becomes 'interrupted'. Called once at app startup
 * before any Jobs UI mounts so the user never sees a stale "running" row
 * left behind by a hard close or crash. Idempotent.
 */
export async function recoverOrphanRuns(): Promise<number> {
	const swept = await dbQuery<number>({
		cmd: 'db_recover_orphan_runs',
		onError: 'recoverOrphanRuns failed',
		fallback: 0
	});
	if (swept > 0) logDebug('jobs', 'recoverOrphanRuns swept stale rows', { swept });
	return swept;
}

/**
 * How `markRunStepFinished` finds the token totals for the step it closes.
 *
 * Injected by the runner at module load rather than passed at each call site:
 * the figures live in the runner's live run state, and there are nine finish
 * calls across four pipelines. An argument threaded through nine places is one
 * a fifth job type silently forgets — the same drift the runner's own
 * `jobTurnPolicy` comment exists to prevent. One provider means every job type
 * records, including ones not written yet.
 */
let stepStatsProvider: ((runId: number, ordering: number) => StepStats | null) | null = null;

export function setStepStatsProvider(
	provider: (runId: number, ordering: number) => StepStats | null
): void {
	stepStatsProvider = provider;
}

export async function markRunStepFinished(
	runId: number,
	ordering: number,
	status: JobRunStepStatus,
	output: string | null,
	error: string | null,
	finishedAt: number
): Promise<void> {
	// Resolved here, at the moment the step closes, so it reflects every call
	// the step made. A step that ran no model calls resolves to null.
	const stats = stepStatsProvider?.(runId, ordering) ?? null;
	await dbMutate({
		cmd: 'db_mark_run_step_finished',
		args: { runId, ordering, status, output, error, finishedAt, stats },
		onError: 'markRunStepFinished failed',
		ctx: { runId, ordering }
	});
}
