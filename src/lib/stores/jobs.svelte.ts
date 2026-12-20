import { dbMutate, dbQuery } from '#lib/stores/dbCall.ts';

export type ScheduleKind = 'manual' | 'hourly' | 'daily' | 'weekly' | 'interval';

/**
 * `research` = the original sequential multi-step pipeline. `audit` = run one
 * prompt N independent times, then cluster + source-verify the findings into a
 * single meta-report. `guided_planning` = an interactive run that asks the user
 * questions and writes a project overview + phased implementation plan.
 * `autonomous_coding` = an unattended coding loop over a folder of plan files
 * (decisions resolved up front via a preflight interview). `camera_digest` =
 * a summary of the cameras' ambient logs over a period.
 *
 * Each type's behavior lives in its module under `#lib/agent/jobs/types/<id>/`.
 */
export type JobType =
	| 'research'
	| 'email_digest'
	| 'news_digest'
	| 'camera_digest'
	| 'notebook_refresh'
	| 'audit'
	| 'guided_planning'
	| 'autonomous_coding'
	| 'asset_generation'
	| 'model_generation'
	| 'email_research'
	| 'github_requests'
	| 'video_sequence'
	| 'backup';

export type Weekday = 'mon' | 'tue' | 'wed' | 'thu' | 'fri' | 'sat' | 'sun';

export type Schedule =
	| { kind: 'manual' }
	| { kind: 'hourly' }
	| { kind: 'daily'; time: string }
	| { kind: 'weekly'; day: Weekday; time: string }
	| { kind: 'interval'; minutes: number };

export interface JobStep {
	id: number;
	ordering: number;
	prompt: string;
	deep_research: boolean;
}

export interface JobStepInput {
	prompt: string;
	deep_research: boolean;
}

/**
 * Fields common to every job shape (summary row, full row, create/update
 * input). Mirrors the Rust job structs' shared columns — keep in step with
 * `src-tauri/src/db/jobs.rs`.
 */
export interface JobCore {
	name: string;
	description: string | null;
	working_dir: string;
	auto_approve_tools: boolean;
	job_type: JobType;
	schedule_kind: ScheduleKind;
	schedule_config: string | null;
	next_due_at: number | null;
}

/**
 * The job whose run created this one (guided planning → assets → coding),
 * and that run. Null for a job made by hand, and for one whose parent was
 * deleted. Written on create only; the Jobs list nests a job under its parent.
 */
export interface JobLineage {
	parent_job_id: number | null;
	parent_run_id: number | null;
}

export interface JobSummary extends JobCore, JobLineage {
	id: number;
	created_at: number;
	updated_at: number;
	step_count: number;
	/** When the user archived it; null when not. The Jobs list hides it. */
	archived_at: number | null;
}

/**
 * Type-specific config as opaque JSON, owned entirely by the job-type modules
 * (`#lib/agent/jobs/types/<id>/`) — each parses and serializes its own shape.
 * Rust stores it verbatim, so adding a job type requires no Rust changes.
 */
export interface TypeConfigColumn {
	type_config: string | null;
}

/**
 * Per-job remote model override (applies to every job type, not just audits).
 * When `model_remote_base_url` is set the job runs all its model calls against
 * this remote server/model instead of the global Settings backend. Remote-only:
 * leaving these null means "use whatever Settings has selected" (local or remote).
 */
export interface ModelOverrideConfig {
	/** Remote base URL (no trailing slash, no /v1). null/blank = use Settings. */
	model_remote_base_url: string | null;
	/** Optional Bearer token for the override server (legacy inline key). */
	model_remote_api_key: string | null;
	/**
	 * Reference to a key in the Settings API-key store (by id). When set,
	 * the runner resolves the actual key value from the store at request
	 * time. Takes precedence over the legacy inline `model_remote_api_key`.
	 */
	model_remote_api_key_id: string | null;
	/** Model ID sent to the override server. */
	model_remote_model_id: string | null;
	/**
	 * Context window (tokens/request) of the override model, used for budget +
	 * compaction math. null = fall back to the global active context size.
	 * Remote models often have a much larger window than the local default, so
	 * leaving this unset would needlessly cap how much the job can hold.
	 */
	model_remote_context_size: number | null;
	/**
	 * Whether the override model accepts image input. null = inherit the global
	 * Settings vision capability; false hides vision tools for this job's turns.
	 */
	model_remote_vision_supported: boolean | null;
	/**
	 * Advanced model behavior as opaque JSON — reasoning override, sampling
	 * source, and the last probe's discovered capabilities. Parsed by
	 * `#lib/agent/jobs/modelAdvanced`; null = every default. Applies to the
	 * global backend too, not just overrides: the reasoning override is
	 * meaningful for any job.
	 */
	model_advanced: string | null;
}

export interface JobWithSteps extends JobCore, TypeConfigColumn, ModelOverrideConfig {
	id: number;
	created_at: number;
	updated_at: number;
	steps: JobStep[];
}

export type JobInput = JobCore & TypeConfigColumn & ModelOverrideConfig & Partial<JobLineage>;

const WEEKDAY_INDEX: Record<Weekday, number> = {
	sun: 0,
	mon: 1,
	tue: 2,
	wed: 3,
	thu: 4,
	fri: 5,
	sat: 6
};

// Pure date math — Date instances here are computational, not reactive
// state. The svelte plugin's prefer-svelte-reactivity rule defaults to
// flagging mutable Date in .svelte.ts files; disable it for these
// helpers since moving them out of this file would split jobs-related
// logic across modules unnecessarily.

/* eslint-disable svelte/prefer-svelte-reactivity */

function nextDailyDue(time: string, now: Date): number {
	const [h, m] = time.split(':').map((n) => parseInt(n, 10));
	const target = new Date(now);
	target.setHours(h, m, 0, 0);
	if (target.getTime() <= now.getTime()) {
		target.setDate(target.getDate() + 1);
	}
	return target.getTime();
}

function nextWeeklyDue(day: Weekday, time: string, now: Date): number {
	const [h, m] = time.split(':').map((n) => parseInt(n, 10));
	const targetDow = WEEKDAY_INDEX[day];
	const target = new Date(now);
	target.setHours(h, m, 0, 0);
	const daysAhead = (targetDow - target.getDay() + 7) % 7;
	if (daysAhead === 0 && target.getTime() <= now.getTime()) {
		target.setDate(target.getDate() + 7);
	} else if (daysAhead > 0) {
		target.setDate(target.getDate() + daysAhead);
	}
	return target.getTime();
}

/**
 * Compute the next unix-ms when a job is due to fire.
 *
 * `prevDue` is the previous next_due_at value, used only by the
 * `interval` schedule so cadence stays steady even if a run took
 * longer than the interval (next due = previous due + minutes,
 * not now + minutes). For the very first scheduling pass `prevDue`
 * should be null so we anchor on `now`.
 *
 * Returns null for `manual` (the scheduler never fires manual jobs).
 */
export function computeNextDueAt(
	schedule: Schedule,
	prevDue: number | null,
	now: Date = new Date()
): number | null {
	switch (schedule.kind) {
		case 'manual':
			return null;
		case 'hourly': {
			// Next top-of-hour, in UTC ms (hours align across timezones).
			const ms = now.getTime();
			return Math.floor(ms / 3_600_000) * 3_600_000 + 3_600_000;
		}
		case 'daily':
			return nextDailyDue(schedule.time, now);
		case 'weekly':
			return nextWeeklyDue(schedule.day, schedule.time, now);
		case 'interval': {
			const ms = schedule.minutes * 60_000;
			if (prevDue !== null && prevDue > 0) {
				// Anchor on the previous due time; if we've drifted multiple
				// intervals behind (e.g. app was closed), skip ahead so we
				// don't fire a burst of catch-up runs.
				let next = prevDue + ms;
				const nowMs = now.getTime();
				if (next <= nowMs) {
					const missed = Math.floor((nowMs - next) / ms) + 1;
					next += missed * ms;
				}
				return next;
			}
			return now.getTime() + ms;
		}
	}
}

/* eslint-enable svelte/prefer-svelte-reactivity */

export function scheduleToConfigJson(schedule: Schedule): string | null {
	switch (schedule.kind) {
		case 'manual':
		case 'hourly':
			return null;
		case 'daily':
			return JSON.stringify({ time: schedule.time });
		case 'weekly':
			return JSON.stringify({ day: schedule.day, time: schedule.time });
		case 'interval':
			return JSON.stringify({ minutes: schedule.minutes });
	}
}

export function configJsonToSchedule(
	kind: ScheduleKind,
	configJson: string | null
): Schedule | null {
	if (kind === 'manual') return { kind: 'manual' };
	if (kind === 'hourly') return { kind: 'hourly' };
	if (!configJson) return null;
	try {
		const parsed = JSON.parse(configJson);
		if (kind === 'daily' && typeof parsed.time === 'string') {
			return { kind: 'daily', time: parsed.time };
		}
		if (kind === 'weekly' && typeof parsed.day === 'string' && typeof parsed.time === 'string') {
			return { kind: 'weekly', day: parsed.day as Weekday, time: parsed.time };
		}
		if (kind === 'interval' && typeof parsed.minutes === 'number') {
			return { kind: 'interval', minutes: parsed.minutes };
		}
	} catch {
		// fall through
	}
	return null;
}

/** A schedule as the job list and editor show it: "Daily 09:00", "Every 30 min". */
export function scheduleLabel(s: Schedule): string {
	switch (s.kind) {
		case 'manual':
			return 'Manual';
		case 'hourly':
			return 'Hourly';
		case 'daily':
			return `Daily ${s.time}`;
		case 'weekly':
			return `Weekly ${s.day} ${s.time}`;
		case 'interval':
			return `Every ${s.minutes} min`;
	}
}

/** A stored job's schedule label; just the kind when its config can't be read. */
export function storedScheduleLabel(kind: ScheduleKind, configJson: string | null): string {
	const s = configJsonToSchedule(kind, configJson);
	if (s) return scheduleLabel(s);
	return kind.charAt(0).toUpperCase() + kind.slice(1);
}

let jobs = $state<JobSummary[]>([]);
let loaded = $state(false);

export function getJobs(): JobSummary[] {
	return jobs;
}

export function isJobsLoaded(): boolean {
	return loaded;
}

export async function loadJobs(): Promise<void> {
	jobs = await dbQuery<JobSummary[]>({
		cmd: 'db_list_jobs',
		fallback: [],
		onError: 'loadJobs failed'
	});
	loaded = true;
}

export function createJob(input: JobInput): Promise<number | null> {
	return dbQuery<number | null>({
		cmd: 'db_create_job',
		args: { input },
		fallback: null,
		onError: 'createJob failed',
		onSuccess: loadJobs
	});
}

export function updateJob(id: number, input: JobInput): Promise<boolean> {
	return dbMutate({
		cmd: 'db_update_job',
		args: { id, input },
		onError: 'updateJob failed',
		ctx: { id },
		onSuccess: loadJobs
	});
}

export function deleteJob(id: number): Promise<boolean> {
	return dbMutate({
		cmd: 'db_delete_job',
		args: { id },
		onError: 'deleteJob failed',
		ctx: { id },
		onSuccess: loadJobs
	});
}

/** Archive or unarchive a job, then reload the list. */
export function setJobArchived(jobId: number, archived: boolean): Promise<boolean> {
	return dbMutate({
		cmd: 'db_job_set_archived',
		args: { jobId, archived },
		onError: 'setJobArchived failed',
		ctx: { jobId },
		onSuccess: loadJobs
	});
}

/**
 * Give a stored job a new name, leaving everything else as stored. An update
 * writes every column but the job's lineage and archive mark, so the job is
 * read first and written back whole.
 */
export async function renameJob(id: number, name: string): Promise<boolean> {
	const job = await getJob(id);
	if (!job) return false;
	return updateJob(id, { ...inputOf(job), name });
}

/** What an update or a create writes, as `job` stores it. */
function inputOf(job: JobWithSteps): JobInput {
	return {
		name: job.name,
		description: job.description,
		working_dir: job.working_dir,
		auto_approve_tools: job.auto_approve_tools,
		job_type: job.job_type,
		schedule_kind: job.schedule_kind,
		schedule_config: job.schedule_config,
		next_due_at: job.next_due_at,
		type_config: job.type_config,
		model_remote_base_url: job.model_remote_base_url,
		model_remote_api_key: job.model_remote_api_key,
		model_remote_api_key_id: job.model_remote_api_key_id,
		model_remote_model_id: job.model_remote_model_id,
		model_remote_context_size: job.model_remote_context_size,
		model_remote_vision_supported: job.model_remote_vision_supported,
		model_advanced: job.model_advanced
	};
}

export function getJob(id: number): Promise<JobWithSteps | null> {
	return dbQuery<JobWithSteps | null>({
		cmd: 'db_get_job',
		args: { id },
		fallback: null,
		onError: 'getJob failed',
		ctx: { id }
	});
}

/**
 * Copy a stored job — config, model and steps — as a new manual job named
 * "<name> (copy)". The schedule is dropped so the copy never fires on its own
 * beside the original. Returns the new job's id, or null on failure.
 */
export async function duplicateJob(id: number): Promise<number | null> {
	const job = await getJob(id);
	if (!job) return null;
	const input: JobInput = {
		...inputOf(job),
		name: `${job.name} (copy)`,
		schedule_kind: 'manual',
		schedule_config: null,
		next_due_at: null
	};
	const newId = await createJob(input);
	if (newId === null || job.steps.length === 0) return newId;
	const steps = job.steps.map((s) => ({ prompt: s.prompt, deep_research: s.deep_research }));
	return (await replaceJobSteps(newId, steps)) ? newId : null;
}

export function replaceJobSteps(jobId: number, steps: JobStepInput[]): Promise<boolean> {
	return dbMutate({
		cmd: 'db_replace_job_steps',
		args: { jobId, steps },
		onError: 'replaceJobSteps failed',
		ctx: { jobId },
		// The list summary includes step_count — without this refresh the
		// just-created job stays at step_count=0 in the list until something
		// else triggers loadJobs, which disables its Run button.
		onSuccess: loadJobs
	});
}
