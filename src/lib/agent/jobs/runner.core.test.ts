import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { ActiveJobRun } from '#lib/ipc/gen/ActiveJobRun.ts';
import type { JobRunWithSteps } from '#lib/stores/jobRuns.svelte.ts';
import type { JobType } from '#lib/stores/jobs.svelte.ts';

const {
	mocks,
	mockModules: m,
	useRunnerFixtures,
	makeJob,
	freshRunner,
	tick
} = await vi.hoisted(() => import('./runner.fixtures.ts'));

vi.mock('@tauri-apps/api/core', () => m.tauriCore());
vi.mock('#lib/agent/runEphemeralTurn.ts', () => m.runEphemeralTurn());
vi.mock('#lib/stores/userQuestion.svelte.ts', () => m.userQuestion());
vi.mock('#lib/stores/jobs.svelte.ts', () => m.jobs());
vi.mock('#lib/stores/jobRuns.svelte.ts', () => m.jobRuns());
vi.mock('#lib/image/index.ts', () => m.image());
vi.mock('#lib/stores/settings.ts', (importOriginal) => m.settings(importOriginal));
vi.mock('#lib/agent/tools/index.ts', () => m.tools());
vi.mock('#lib/stores/approvalOverride.ts', () => m.approvalOverride());
vi.mock('#lib/agent/inferenceQueue.svelte.ts', () => m.inferenceQueue());

// The app as it ships: haruspex-core runs the types it owns. `desktop` is
// whether this is the desktop window or a browser.
const runtime = vi.hoisted(() => ({ desktop: true }));
vi.mock('#lib/ipc/coreCutover.ts', () => ({ isCoreCutoverActive: () => true }));
vi.mock('#lib/ipc/transport.ts', async (orig) => ({
	...(await orig<object>()),
	isTauriRuntime: () => runtime.desktop
}));
const core = vi.hoisted(() => ({
	jobs_run_now: vi.fn(),
	jobs_cancel_run: vi.fn(),
	jobs_list_active: vi.fn()
}));
vi.mock('#lib/ipc/rpc.ts', () => ({ rpc: core }));
const toasts = vi.hoisted(() => ({ showToast: vi.fn() }));
vi.mock('#lib/stores/toasts.svelte.ts', () => toasts);
const notebook = vi.hoisted(() => ({ saveRunResults: vi.fn() }));
vi.mock('#lib/agent/jobs/notebookOutput.ts', async (orig) => ({
	...(await orig<object>()),
	saveRunResults: notebook.saveRunResults
}));

useRunnerFixtures();

const RESEARCH = 1;
const PLANNING = 2;
/** A type the core doesn't run: the tests register it as the window's. */
const WINDOW_TYPE = 'window_only_test' as JobType;

/** A stored run of the research job, as the core writes it. */
function storedRun(
	id: number,
	status: JobRunWithSteps['status'],
	steps: Array<[JobRunWithSteps['steps'][number]['status'], string | null]>
): JobRunWithSteps {
	return {
		id,
		job_id: RESEARCH,
		status,
		trigger: 'manual',
		queued_at: 10,
		started_at: 20,
		finished_at: status === 'running' ? null : 90,
		error: status === 'failed' ? 'the model fell over' : null,
		planning_state: null,
		model_id: 'mock',
		model_thinking: null,
		model_effort: null,
		context_size: 8192,
		result_json: null,
		steps: steps.map(([stepStatus, output], ordering) => ({
			id: ordering,
			run_id: id,
			ordering,
			prompt_authored: `step ${ordering + 1}`,
			prompt_rendered: `step ${ordering + 1}`,
			status: stepStatus,
			output,
			started_at: stepStatus === 'pending' ? null : 20,
			finished_at: output === null ? null : 50,
			error: stepStatus === 'failed' ? 'the model fell over' : null,
			stats: null
		}))
	};
}

function active(runId: number, status: 'queued' | 'running', trigger = 'scheduled'): ActiveJobRun {
	return { jobId: RESEARCH, runId, jobType: 'research', status, trigger, startedAt: 20 };
}

function progress(runId: number, status: string, detail: string | null = null) {
	return { type: 'jobProgress' as const, job_id: RESEARCH, run_id: runId, status, detail };
}

beforeEach(() => {
	runtime.desktop = true;
	// The core queues run 500 and lists it, until a test says it started.
	core.jobs_run_now.mockReset().mockResolvedValue(500);
	core.jobs_list_active.mockReset().mockResolvedValue([active(500, 'queued', 'manual')]);
	core.jobs_cancel_run.mockReset().mockResolvedValue(true);
	mocks.getJobRun.mockResolvedValue(storedRun(500, 'queued', [['pending', null]]));
	toasts.showToast.mockReset();
	mocks.getJob.mockImplementation(async (id: number) =>
		id === RESEARCH
			? makeJob({ id, name: 'Morning research' })
			: makeJob({ id, name: 'Plan it', job_type: WINDOW_TYPE, working_dir: '/tmp/repo' })
	);
	mocks.getJobs.mockReturnValue([
		{ id: RESEARCH, name: 'Morning research', job_type: 'research' },
		{ id: PLANNING, name: 'Plan it', job_type: WINDOW_TYPE }
	]);
	mocks.runEphemeralTurn.mockImplementation(() => new Promise(() => {}));
});

describe('jobs runner — a type haruspex-core owns', () => {
	it('starts in the core, and waits in its queue until the core says it runs', async () => {
		const r = await freshRunner();
		expect(await r.enqueue(RESEARCH, 'manual')).toBe(500);
		await tick();

		expect(core.jobs_run_now).toHaveBeenCalledWith({ jobId: RESEARCH, trigger: 'manual' });
		expect(mocks.createJobRun).not.toHaveBeenCalled();
		expect(mocks.runEphemeralTurn).not.toHaveBeenCalled();
		expect(r.getPendingQueue()).toEqual([
			{ runId: 500, jobId: RESEARCH, jobName: 'Morning research', trigger: 'manual' }
		]);
		expect(r.getActiveRuns()).toEqual([]);
	});

	it('returns null when the core refuses the run', async () => {
		core.jobs_run_now.mockRejectedValue(new Error('Lean mode pauses this job type.'));
		const r = await freshRunner();
		expect(await r.enqueue(RESEARCH, 'manual')).toBeNull();
		await tick();
		expect(core.jobs_list_active).not.toHaveBeenCalled();
		expect(r.getQueueDepth()).toBe(0);
	});

	it('shows a run started by hand even when it was over before the window looked', async () => {
		core.jobs_list_active.mockResolvedValue([]);
		mocks.getJobRun.mockResolvedValue(storedRun(500, 'succeeded', [['succeeded', 'Done']]));
		const r = await freshRunner();

		await r.enqueue(RESEARCH, 'manual');
		await tick();

		expect(r.getCurrentRun()).toMatchObject({ id: 500, status: 'succeeded' });
		expect(r.getQueueDepth()).toBe(0);
	});

	it('leaves a quick run nobody asked to see in the history', async () => {
		core.jobs_list_active.mockResolvedValue([]);
		mocks.getJobRun.mockResolvedValue(storedRun(500, 'succeeded', [['succeeded', 'Done']]));
		const r = await freshRunner();

		await r.enqueue(RESEARCH, 'email');
		await tick();

		expect(r.getCurrentRun()).toBeNull();
	});

	it('shows the run from its stored steps as the core reports progress', async () => {
		const r = await freshRunner();
		await r.enqueue(RESEARCH, 'manual');
		mocks.getJobRun.mockResolvedValue(
			storedRun(500, 'running', [
				['succeeded', 'Findings A'],
				['running', null]
			])
		);

		r.applyCoreJobProgress(progress(500, 'running', 'Research step 2/2'));
		await tick();

		const run = r.getCurrentRun();
		expect(run).toMatchObject({
			id: 500,
			jobName: 'Morning research',
			jobType: 'research',
			status: 'running',
			currentStepIndex: 1
		});
		expect(run?.steps.map((s) => [s.status, s.output, s.streaming])).toEqual([
			['succeeded', 'Findings A', ''],
			['running', '', 'Research step 2/2']
		]);
		expect(r.getActiveRunForJob(RESEARCH)?.id).toBe(500);
		// The list read at enqueue still says "queued"; the run is not shown twice.
		r.syncCoreActiveRuns([active(500, 'queued', 'manual')]);
		expect(r.getQueueDepth()).toBe(0);
	});

	it('keeps a finished run in view with its error, and refreshes the history', async () => {
		const r = await freshRunner();
		await r.enqueue(RESEARCH, 'manual');
		mocks.getJobRun.mockResolvedValue(storedRun(500, 'running', [['running', null]]));
		r.applyCoreJobProgress(progress(500, 'running'));
		await tick();

		mocks.getJobRun.mockResolvedValue(storedRun(500, 'failed', [['failed', null]]));
		r.applyCoreJobProgress(progress(500, 'failed', 'the model fell over'));
		await tick();

		expect(r.getCurrentRun()).toMatchObject({
			status: 'failed',
			error: 'the model fell over',
			finishedAt: 90
		});
		expect(r.getActiveRuns()).toEqual([]);
		expect(mocks.loadRunsForJob).toHaveBeenCalledWith(RESEARCH);
		expect(mocks.markRunFinished).not.toHaveBeenCalled();
	});

	it('cancels in the core, running or still queued', async () => {
		const r = await freshRunner();
		await r.enqueue(RESEARCH, 'manual');
		await tick();
		expect(r.removeQueuedRun(500)).toBe(true);
		expect(core.jobs_cancel_run).toHaveBeenCalledWith({ runId: 500 });
		expect(r.getQueueDepth()).toBe(0);

		core.jobs_run_now.mockResolvedValue(501);
		core.jobs_list_active.mockResolvedValue([active(501, 'running', 'manual')]);
		mocks.getJobRun.mockResolvedValue(storedRun(501, 'queued', [['pending', null]]));
		await r.enqueue(RESEARCH, 'manual');
		mocks.getJobRun.mockResolvedValue(storedRun(501, 'running', [['running', null]]));
		r.applyCoreJobProgress(progress(501, 'running'));
		await tick();
		r.cancel(501);
		expect(core.jobs_cancel_run).toHaveBeenLastCalledWith({ runId: 501 });
	});

	it('picks up runs the core started itself, and lists its queue', async () => {
		const r = await freshRunner();
		mocks.getJobRun.mockResolvedValue(storedRun(700, 'running', [['running', null]]));

		r.syncCoreActiveRuns([active(700, 'running'), active(701, 'queued')]);
		await tick();

		expect(r.getActiveRuns().map((run) => run.id)).toEqual([700]);
		expect(r.getPendingQueue()).toEqual([
			{ runId: 701, jobId: RESEARCH, jobName: 'Morning research', trigger: 'scheduled' }
		]);
	});

	it('settles a run whose last event was missed, once the core no longer lists it', async () => {
		const r = await freshRunner();
		mocks.getJobRun.mockResolvedValue(storedRun(700, 'running', [['running', null]]));
		r.syncCoreActiveRuns([active(700, 'running')]);
		await tick();

		mocks.getJobRun.mockResolvedValue(storedRun(700, 'succeeded', [['succeeded', 'Done']]));
		r.syncCoreActiveRuns([]);
		await tick();

		expect(r.getActiveRuns()).toEqual([]);
		expect(r.getCurrentRun()).toMatchObject({ id: 700, status: 'succeeded' });
	});
});

describe('jobs runner — a core run that saved its results to a notebook', () => {
	/** An audit whose finished core run stored `result`. */
	function auditRun(result: object) {
		notebook.saveRunResults.mockReset().mockResolvedValue(null);
		mocks.getJob.mockImplementation(async (id: number) =>
			makeJob({
				id,
				name: 'Repo audit',
				job_type: 'audit',
				type_config: '{"notebook_output":"new"}'
			})
		);
		mocks.getJobRun.mockResolvedValue({
			...storedRun(500, 'succeeded', [['succeeded', 'Report']]),
			result_json: JSON.stringify(result)
		});
	}

	it('tells what the core saved once, and saves nothing itself', async () => {
		auditRun({
			numRuns: 1,
			findings: [],
			savedToNotebook: { notebookId: 'nb-1', message: 'Saved Repo audit’s results to X.' }
		});
		const r = await freshRunner();

		r.applyCoreJobProgress(progress(500, 'running'));
		await tick();
		expect(toasts.showToast).not.toHaveBeenCalled();
		r.applyCoreJobProgress(progress(500, 'succeeded'));
		r.applyCoreJobProgress(progress(500, 'succeeded'));
		await tick();

		expect(notebook.saveRunResults).not.toHaveBeenCalled();
		expect(toasts.showToast).toHaveBeenCalledTimes(1);
		expect(toasts.showToast).toHaveBeenCalledWith(
			'Saved Repo audit’s results to X.',
			expect.objectContaining({ kind: 'success', actionLabel: 'Open' })
		);
	});

	it("says when the core's save failed, and nothing when it saved nothing", async () => {
		auditRun({ numRuns: 1, findings: [], savedToNotebook: { error: 'Saving failed: disk' } });
		const r = await freshRunner();
		r.applyCoreJobProgress(progress(500, 'succeeded'));
		await tick();
		expect(toasts.showToast).toHaveBeenCalledWith('Saving failed: disk', { kind: 'error' });

		toasts.showToast.mockReset();
		auditRun({ numRuns: 1, findings: [] });
		r.applyCoreJobProgress(progress(501, 'succeeded'));
		await tick();
		expect(toasts.showToast).not.toHaveBeenCalled();
	});
});

describe('jobs runner — a type the window runs, beside the core', () => {
	/**
	 * The runner, with a type only the window runs (every real type runs in
	 * the core now) that can start and then just runs.
	 */
	async function windowRunner() {
		const r = await freshRunner();
		const { getJobType, registerJobType } = await import('#lib/agent/jobs/types/registry.ts');
		registerJobType({
			...getJobType('video_sequence')!,
			id: WINDOW_TYPE,
			available: async () => true,
			// The run itself is not under test: it holds its folder until stopped.
			runPipeline: () => new Promise(() => {})
		});
		return r;
	}

	it('runs in this window, with no call to the core', async () => {
		const r = await windowRunner();
		expect(await r.enqueue(PLANNING, 'manual')).toBe(100);

		expect(core.jobs_run_now).not.toHaveBeenCalled();
		expect(mocks.createJobRun).toHaveBeenCalled();
		expect(r.getActiveRunForJob(PLANNING)?.id).toBe(100);
	});

	it("is not touched by the core's list of runs", async () => {
		mocks.getJob.mockImplementation(async (id: number) =>
			makeJob({ id, name: `plan ${id}`, job_type: WINDOW_TYPE, working_dir: '/tmp/repo' })
		);
		const r = await windowRunner();
		await r.enqueue(PLANNING, 'manual');
		// The same folder: this one waits in the window's own queue.
		await r.enqueue(3, 'manual');
		expect(r.getQueueDepth()).toBe(1);

		r.syncCoreActiveRuns([]);
		await tick();
		r.syncCoreActiveRuns([active(701, 'queued')]);

		expect(r.getActiveRunForJob(PLANNING)?.id).toBe(100);
		expect(r.getPendingQueue().map((q) => q.runId)).toEqual([101, 701]);
	});

	it('is cancelled here, not in the core', async () => {
		const r = await windowRunner();
		await r.enqueue(PLANNING, 'manual');
		r.cancel(100);
		await tick();
		expect(core.jobs_cancel_run).not.toHaveBeenCalled();
	});

	it('cannot start from a browser, and says so when asked by hand', async () => {
		runtime.desktop = false;
		const r = await windowRunner();

		expect(await r.enqueue(PLANNING, 'manual')).toBeNull();
		expect(toasts.showToast).toHaveBeenCalledWith(
			'This job type runs in the Haruspex app, not in a browser.',
			{ kind: 'error' }
		);
		expect(await r.enqueue(PLANNING, 'scheduled')).toBeNull();
		expect(toasts.showToast).toHaveBeenCalledTimes(1);
		expect(mocks.createJobRun).not.toHaveBeenCalled();

		// A type the core owns still starts from a browser.
		expect(await r.enqueue(RESEARCH, 'manual')).toBe(500);
	});
});
