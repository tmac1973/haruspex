import { describe, expect, it } from 'vitest';
import type { JobRunStep, JobRunWithSteps } from '#lib/stores/jobRuns.svelte.ts';
import { coreRunState, type StatsReader } from '#lib/agent/jobs/coreSync.ts';

function step(ordering: number, over: Partial<JobRunStep> = {}): JobRunStep {
	return {
		id: ordering,
		run_id: 9,
		ordering,
		prompt_authored: `authored ${ordering}`,
		prompt_rendered: '',
		status: 'pending',
		output: null,
		started_at: null,
		finished_at: null,
		error: null,
		stats: null,
		...over
	};
}

function run(over: Partial<JobRunWithSteps> = {}): JobRunWithSteps {
	return {
		id: 9,
		job_id: 3,
		status: 'running',
		trigger: 'scheduled',
		queued_at: 100,
		started_at: 200,
		finished_at: null,
		error: null,
		planning_state: null,
		model_id: 'qwen',
		model_thinking: true,
		model_effort: 'low',
		context_size: 16384,
		result_json: null,
		steps: [],
		...over
	};
}

const JOB = { name: 'News', jobType: 'news_digest' as const };

/** A stand-in for the runner's `stepStatsFromWire`: the two figures the tests read. */
const readStats: StatsReader = (stats) =>
	stats ? ({ calls: stats.model_calls, promptTokens: stats.tokens_prompt } as never) : null;

describe('coreRunState', () => {
	it("shows the coding loop's live checklist on the running step only", () => {
		const checklist = [
			{ label: '01. Parser', status: 'done' },
			{ label: '02. Printer', status: 'running', detail: 'attempt 2/3' },
			{ label: '03. Odd', status: 'something new' }
		];
		const state = coreRunState(
			run({
				steps: [step(0, { status: 'succeeded' }), step(1, { status: 'running' }), step(2)]
			}),
			{ name: 'Build', jobType: 'autonomous_coding' },
			readStats,
			'Iteration 4 — 02. Printer',
			checklist
		);
		expect(state.steps[0].checklist).toBeNull();
		expect(state.steps[2].checklist).toBeNull();
		expect(state.steps[1].checklist).toEqual([
			{ label: '01. Parser', status: 'done' },
			{ label: '02. Printer', status: 'running', detail: 'attempt 2/3' },
			{ label: '03. Odd', status: 'todo' }
		]);
		expect(state.steps[1].streaming).toBe('Iteration 4 — 02. Printer');
	});

	it('shows a running run on its running step, with the progress line', () => {
		const state = coreRunState(
			run({
				steps: [
					step(0, {
						status: 'succeeded',
						prompt_rendered: 'Fetch',
						output: '- BBC: 4 items',
						started_at: 200,
						finished_at: 210
					}),
					step(1, { status: 'running', started_at: 210 })
				]
			}),
			JOB,
			readStats,
			'Picking from 4 news items'
		);

		expect(state).toMatchObject({
			id: 9,
			jobId: 3,
			jobName: 'News',
			jobType: 'news_digest',
			status: 'running',
			currentStepIndex: 1,
			startedAt: 200,
			finishedAt: null,
			contextSize: 16384,
			environment: { modelId: 'qwen', modelThinking: true, modelEffort: 'low', contextSize: 16384 }
		});
		expect(state.steps[0]).toMatchObject({
			status: 'succeeded',
			promptRendered: 'Fetch',
			output: '- BBC: 4 items',
			streaming: ''
		});
		expect(state.steps[1]).toMatchObject({
			status: 'running',
			// Not rendered yet: the authored prompt stands in.
			promptRendered: 'authored 1',
			streaming: 'Picking from 4 news items'
		});
	});

	it('shows a failed run on the step that failed, with what it spent', () => {
		const state = coreRunState(
			run({
				status: 'failed',
				error: 'The reply has no JSON object.',
				finished_at: 300,
				steps: [
					step(0, { status: 'succeeded', output: 'ok' }),
					step(1, {
						status: 'failed',
						error: 'The reply has no JSON object.',
						stats: {
							tokens_prompt: 24,
							tokens_completion: 16,
							tokens_reasoning: 0,
							tokens_reasoning_exact: false,
							peak_prompt_tokens: 12,
							model_calls: 2,
							reasoning_ms: 0,
							total_ms: 40,
							turn_stats: null
						}
					}),
					step(2)
				]
			}),
			JOB,
			readStats
		);

		expect(state.status).toBe('failed');
		expect(state.error).toBe('The reply has no JSON object.');
		expect(state.finishedAt).toBe(300);
		expect(state.currentStepIndex).toBe(1);
		expect(state.steps.map((s) => s.status)).toEqual(['succeeded', 'failed', 'pending']);
		expect(state.steps[1].thinking).toMatchObject({ calls: 2, promptTokens: 24 });
		expect(state.steps[0].thinking).toBeNull();
	});

	it('reads a run cut off by a restart as failed, and a skipped step as pending', () => {
		const state = coreRunState(
			run({ status: 'interrupted', steps: [step(0, { status: 'skipped' })] }),
			JOB,
			readStats
		);
		expect(state.status).toBe('failed');
		expect(state.steps[0].status).toBe('pending');
		expect(state.currentStepIndex).toBe(0);
	});

	it('falls back on the queue time and a name by id when it has nothing better', () => {
		const state = coreRunState(
			run({ started_at: null, context_size: null }),
			{ name: '', jobType: 'research' },
			readStats
		);
		expect(state.jobName).toBe('Job #3');
		expect(state.startedAt).toBe(100);
		expect(state.contextSize).toBe(0);
	});
});
