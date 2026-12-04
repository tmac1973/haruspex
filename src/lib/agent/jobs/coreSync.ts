/**
 * Pure builders translating `haruspex-core` `ActiveJobRun` and `db_get_job_run`
 * records into `RunState` / `RunStepState` snapshots for the live Jobs & Home UI.
 */

import type { ActiveJobRun } from '#lib/ipc/gen/ActiveJobRun.ts';
import { getJobRun, type JobRunWithSteps } from '#lib/stores/jobRuns.svelte.ts';
import type { JobType } from '#lib/stores/jobs.svelte.ts';
import type {
	RunState,
	RunStatus,
	RunStepState,
	StepStatus
} from '#lib/agent/jobs/runner.svelte.ts';

function toRunStatus(status: string): RunStatus {
	if (status === 'completed' || status === 'succeeded') return 'succeeded';
	if (status === 'failed') return 'failed';
	if (status === 'cancelled') return 'cancelled';
	if (status === 'needs_input') return 'needs_input';
	return 'running';
}

function toStepStatus(status: string): StepStatus {
	if (status === 'succeeded' || status === 'completed') return 'succeeded';
	if (status === 'failed') return 'failed';
	if (status === 'cancelled') return 'cancelled';
	if (status === 'running') return 'running';
	return 'pending';
}

function defaultStep(detail: string | null, startedAt: number): RunStepState {
	return {
		index: 0,
		promptAuthored: detail ?? 'Running job…',
		promptRendered: detail ?? 'Running job…',
		deepResearch: false,
		description: detail,
		checklist: null,
		status: 'running',
		streaming: detail ?? '',
		output: '',
		reasoning: '',
		usage: null,
		thinking: null,
		error: null,
		searchSteps: [],
		sizeWarning: null,
		startedAt,
		finishedAt: null
	};
}

export function buildCoreRunState(
	active: ActiveJobRun,
	jobName: string,
	existing?: RunState
): RunState {
	const status = toRunStatus(active.status);
	const detail = active.detail ?? null;
	if (existing) {
		const steps = existing.steps.length
			? existing.steps.map((s, idx) =>
					idx === existing.currentStepIndex
						? { ...s, description: detail ?? s.description, streaming: detail ?? s.streaming }
						: s
				)
			: [defaultStep(detail, active.startedAt)];
		return { ...existing, jobName: jobName || existing.jobName, status, steps };
	}
	return {
		id: active.runId,
		jobId: active.jobId,
		jobName: jobName || `Job #${active.jobId}`,
		jobType: (active.jobType as JobType) || 'research',
		contextSize: 32768,
		environment: { modelId: null, modelThinking: null, modelEffort: null, contextSize: null },
		steps: [defaultStep(detail, active.startedAt)],
		currentStepIndex: 0,
		status,
		error: null,
		waitingForSlot: false,
		startedAt: active.startedAt,
		finishedAt: null
	};
}

function mapDbStep(
	st: JobRunWithSteps['steps'][number],
	idx: number,
	prev?: RunStepState
): RunStepState {
	return {
		index: idx,
		promptAuthored: st.prompt_authored,
		promptRendered: st.prompt_rendered ?? st.prompt_authored,
		deepResearch: false,
		description: prev?.description ?? null,
		checklist: null,
		status: toStepStatus(st.status),
		streaming: '',
		output: st.output ?? '',
		reasoning: '',
		usage: null,
		thinking: null,
		error: st.error ?? null,
		searchSteps: prev?.searchSteps ?? [],
		sizeWarning: null,
		startedAt: st.started_at ?? null,
		finishedAt: st.finished_at ?? null
	};
}

function mergeEnvironment(
	dbRun: JobRunWithSteps,
	prev?: RunState['environment']
): RunState['environment'] {
	return {
		modelId: dbRun.model_id ?? prev?.modelId ?? null,
		modelThinking: dbRun.model_thinking ?? prev?.modelThinking ?? null,
		modelEffort: dbRun.model_effort ?? prev?.modelEffort ?? null,
		contextSize: dbRun.context_size ?? prev?.contextSize ?? null
	};
}

export function mergeDbRunIntoState(
	dbRun: JobRunWithSteps,
	jobName: string,
	jobType: JobType,
	existing?: RunState
): RunState {
	const steps = dbRun.steps.map((st, idx) => mapDbStep(st, idx, existing?.steps[idx]));
	return {
		id: dbRun.id,
		jobId: dbRun.job_id,
		jobName: jobName || existing?.jobName || `Job #${dbRun.job_id}`,
		jobType: existing?.jobType ?? jobType,
		contextSize: dbRun.context_size ?? existing?.contextSize ?? 32768,
		environment: mergeEnvironment(dbRun, existing?.environment),
		steps,
		currentStepIndex: Math.max(0, steps.length - 1),
		status: toRunStatus(dbRun.status),
		error: dbRun.error ?? null,
		waitingForSlot: false,
		startedAt: dbRun.started_at ?? existing?.startedAt ?? Date.now(),
		finishedAt: dbRun.finished_at ?? Date.now()
	};
}

export async function fetchCoreRunWithSteps(runId: number): Promise<JobRunWithSteps | null> {
	return getJobRun(runId);
}
