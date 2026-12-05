/**
 * The jobs tables, in memory, for the UI end-to-end tests: just enough of
 * `src-tauri/src/db/jobs.rs` and `runs.rs` for a job to be created, listed
 * and read back. Runs are `haruspex-core`'s, which the UI tests have none of. One page load, one database.
 */
import type {
	JobInput,
	JobLineage,
	JobStep,
	JobStepInput,
	JobSummary,
	JobWithSteps
} from '#lib/stores/jobs.svelte.ts';
import type { JobRunStep, JobRunSummary } from '#lib/stores/jobRuns.svelte.ts';

type Args = Record<string, unknown> | undefined;

interface Run extends JobRunSummary {
	steps: JobRunStep[];
}

type StoredJob = JobWithSteps & Partial<JobLineage> & { archived_at?: number | null };

const jobs = new Map<number, StoredJob>();
const runs = new Map<number, Run>();
let nextId = 1;

function summary(j: StoredJob): JobSummary {
	return {
		id: j.id,
		name: j.name,
		description: j.description,
		working_dir: j.working_dir,
		auto_approve_tools: j.auto_approve_tools,
		job_type: j.job_type,
		schedule_kind: j.schedule_kind,
		schedule_config: j.schedule_config,
		next_due_at: j.next_due_at,
		created_at: j.created_at,
		updated_at: j.updated_at,
		step_count: j.steps.length,
		parent_job_id: j.parent_job_id ?? null,
		parent_run_id: j.parent_run_id ?? null,
		archived_at: j.archived_at ?? null
	};
}

function runSummary(r: Run): JobRunSummary {
	// eslint-disable-next-line @typescript-eslint/no-unused-vars
	const { steps, ...rest } = r;
	return rest;
}

export const JOBS_DB: Record<string, (a: Args) => unknown> = {
	db_list_jobs: () => [...jobs.values()].map(summary),
	db_get_job: (a) => jobs.get(a?.id as number) ?? null,
	db_create_job: (a) => {
		const id = nextId++;
		const now = Date.now();
		jobs.set(id, { ...(a?.input as JobInput), id, created_at: now, updated_at: now, steps: [] });
		return id;
	},
	db_update_job: (a) => {
		const j = jobs.get(a?.id as number);
		if (j) {
			const input = a?.input as JobInput;
			const archived_at = input.schedule_kind === 'manual' ? j.archived_at : null;
			jobs.set(j.id, { ...j, ...input, updated_at: Date.now(), archived_at });
		}
		return null;
	},
	db_delete_job: (a) => {
		jobs.delete(a?.id as number);
		for (const j of jobs.values()) {
			if (j.parent_job_id === a?.id) {
				j.parent_job_id = null;
				j.parent_run_id = null;
			}
		}
		return null;
	},
	db_replace_job_steps: (a) => {
		const j = jobs.get(a?.jobId as number);
		if (j) {
			j.steps = (a?.steps as JobStepInput[]).map((s, ordering): JobStep => ({
				id: nextId++,
				ordering,
				...s
			}));
		}
		return null;
	},
	db_job_set_archived: (a) => {
		const j = jobs.get(a?.jobId as number);
		if (j) j.archived_at = a?.archived ? Date.now() : null;
		return null;
	},

	db_list_job_runs: (a) =>
		[...runs.values()]
			.filter((r) => r.job_id === a?.jobId)
			.map(runSummary)
			.reverse(),
	db_get_job_run: (a) => runs.get(a?.runId as number) ?? null,
	db_delete_job_run: (a) => {
		runs.delete(a?.runId as number);
		return null;
	},
	db_delete_all_job_runs: (a) => {
		for (const r of runs.values()) if (r.job_id === a?.jobId) runs.delete(r.id);
		return null;
	},
	db_mark_run_finished: (a) => {
		const r = runs.get(a?.runId as number);
		if (r)
			Object.assign(r, { status: a?.status, finished_at: a?.finishedAt, error: a?.error ?? null });
		return null;
	}
};
