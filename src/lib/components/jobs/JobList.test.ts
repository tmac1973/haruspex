import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent } from '@testing-library/svelte';
import JobList, { _resetForTests } from './JobList.svelte';
import { pickFromRowMenu, renderRowMenuHost } from '#lib/testing/rowMenu.ts';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore({}, () => {
		throw new Error('not available');
	})
);

const job = {
	id: 7,
	name: 'Hangman plan',
	description: null,
	job_type: 'guided_planning',
	schedule_kind: 'manual',
	schedule_config: null,
	step_count: 0,
	created_at: 1,
	updated_at: 1,
	parent_job_id: null as number | null,
	parent_run_id: null as number | null,
	archived_at: null as number | null
};

/** What the planning job's run 3 started: assets, which started coding. */
const assets = {
	...job,
	id: 8,
	name: 'Hangman plan — assets',
	created_at: 2,
	updated_at: 2,
	parent_job_id: 7,
	parent_run_id: 3
};
const coding = {
	...job,
	id: 9,
	name: 'Hangman plan — coding',
	created_at: 3,
	updated_at: 3,
	parent_job_id: 8,
	parent_run_id: 4
};
const headlines = { ...job, id: 10, name: 'Morning headlines', description: 'news' };

const store = vi.hoisted(() => ({
	jobs: [] as unknown[],
	deleteJob: vi.fn<(id: number) => Promise<boolean>>(async () => true),
	duplicateJob: vi.fn<(id: number) => Promise<number | null>>(async () => 11),
	setJobArchived: vi.fn<(id: number, archived: boolean) => Promise<boolean>>(async () => true),
	renameJob: vi.fn<(id: number, name: string) => Promise<boolean>>(async () => true)
}));

vi.mock('#lib/stores/jobs.svelte.ts', async (importOriginal) => ({
	...(await importOriginal<typeof import('#lib/stores/jobs.svelte.ts')>()),
	getJobs: () => store.jobs,
	deleteJob: store.deleteJob,
	duplicateJob: store.duplicateJob,
	setJobArchived: store.setJobArchived,
	renameJob: store.renameJob
}));

const runner = vi.hoisted(() => ({
	current: null as null | { jobId: number; jobName: string; status: string },
	queue: [] as Array<{ jobName: string }>,
	oneAtATime: false
}));

vi.mock('#lib/agent/jobs/runner.svelte.ts', () => ({
	getActiveRuns: () => (runner.current ? [runner.current] : []),
	getOneRunAtATime: () => runner.oneAtATime,
	setOneRunAtATime: (on: boolean) => (runner.oneAtATime = on),
	getQueueDepth: () => runner.queue.length,
	getPendingQueue: () => runner.queue
}));

vi.mock('#lib/agent/jobs/types/index.ts', () => ({
	ensureTypeAvailabilityLoaded: () => Promise.resolve(),
	getJobType: () => ({
		badgeLabel: 'Plan',
		badgeTone: '',
		hasPlannedSteps: false
	}),
	isJobTypeAvailable: () => true
}));

beforeEach(() => {
	vi.clearAllMocks();
	runner.current = null;
	runner.queue = [];
	store.jobs = [job];
	_resetForTests();
});

describe('JobList', () => {
	it('selects a job when its row is clicked', async () => {
		const onselect = vi.fn();
		render(JobList, { selectedId: null, onselect, onrun: vi.fn() });

		await fireEvent.click(screen.getByText('Hangman plan'));
		expect(onselect).toHaveBeenCalledWith(7);
	});

	/**
	 * A live run no longer locks the list: you browse and edit while it runs,
	 * and the run's own job is marked so you can find it.
	 */
	describe('while a run is live', () => {
		beforeEach(() => {
			runner.current = { jobId: 7, jobName: 'Hangman plan', status: 'running' };
		});

		it('still selects jobs and opens New', async () => {
			const onselect = vi.fn();
			render(JobList, { selectedId: null, onselect, onrun: vi.fn() });
			await fireEvent.click(screen.getByText('Hangman plan'));
			await fireEvent.click(screen.getByText('+ New'));
			expect(onselect).toHaveBeenCalledWith(7);
			expect(onselect).toHaveBeenCalledWith('new');
		});

		it('marks the running job', () => {
			render(JobList, { selectedId: null, onselect: vi.fn(), onrun: vi.fn() });
			const row = screen.getByText('Hangman plan').closest('.row')!;
			expect(row.querySelector('[aria-label="Running"]')).not.toBeNull();
		});

		it('says ▶ will run now or after the current run', async () => {
			const onrun = vi.fn();
			render(JobList, { selectedId: null, onselect: vi.fn(), onrun });
			await fireEvent.click(screen.getByTitle('Run now, or after the current run finishes'));
			expect(onrun).toHaveBeenCalledWith(7);
		});

		it('lists the running and queued jobs, in order, in the badge tooltip', () => {
			runner.queue = [{ jobName: 'Game — coding' }, { jobName: 'Audit' }];
			render(JobList, { selectedId: null, onselect: vi.fn(), onrun: vi.fn() });
			expect(
				screen
					.getByText(/1 running/)
					.closest('.queue-badge')!
					.getAttribute('title')
			).toBe('Running: Hangman plan\n1. Game — coding\n2. Audit');
		});
	});

	it('marks nothing when no run is live', () => {
		render(JobList, { selectedId: null, onselect: vi.fn(), onrun: vi.fn() });
		expect(document.querySelector('[aria-label="Running"]')).toBeNull();
	});

	/**
	 * The list used to call `enqueue` itself, which reads the STORED job —
	 * so running from here while the editor held unsaved edits silently ran
	 * the old version. The tab owns enqueueing now because it is the only
	 * place that knows the editor is dirty.
	 */
	it('delegates running to the tab rather than enqueueing itself', async () => {
		const onrun = vi.fn();
		const onselect = vi.fn();
		render(JobList, { selectedId: null, onselect, onrun });

		await fireEvent.click(screen.getByTitle('Run now'));
		expect(onrun).toHaveBeenCalledWith(7);
		// The row click behind the button must not also fire.
		expect(onselect).not.toHaveBeenCalled();
	});

	describe('jobs a run started', () => {
		beforeEach(() => {
			store.jobs = [job, assets, coding, headlines];
		});

		const names = () =>
			[...document.querySelectorAll('.row .name')].map((n) => n.firstChild?.textContent?.trim());

		it('nests them under the job that started them, closed', async () => {
			render(JobList, { selectedId: null, onselect: vi.fn(), onrun: vi.fn() });
			expect(screen.queryByText('Hangman plan — assets')).toBeNull();
			screen.getByText(/2 started/);

			await fireEvent.click(screen.getByLabelText('Show the jobs it started'));
			screen.getByText('Hangman plan — assets');
			// The asset job's own coding job stays closed under it.
			expect(screen.queryByText('Hangman plan — coding')).toBeNull();
		});

		it('opens the way down to a selected job', () => {
			render(JobList, { selectedId: 9, onselect: vi.fn(), onrun: vi.fn() });
			screen.getByText('Hangman plan — coding');
		});

		it('marks a closed parent when a job below it is running', () => {
			runner.current = { jobId: 9, jobName: 'Hangman plan — coding', status: 'running' };
			store.jobs = [
				{ ...job, id: 70 },
				{ ...assets, id: 80, parent_job_id: 70 },
				{ ...coding, parent_job_id: 80 }
			];
			render(JobList, { selectedId: null, onselect: vi.fn(), onrun: vi.fn() });
			screen.getByLabelText('A job it started is running');
		});

		it('filters by name and keeps the jobs above a match', async () => {
			render(JobList, { selectedId: null, onselect: vi.fn(), onrun: vi.fn() });
			await fireEvent.input(screen.getByLabelText('Filter jobs'), {
				target: { value: 'coding' }
			});
			screen.getByText('Hangman plan — coding');
			expect(screen.queryByText('Morning headlines')).toBeNull();
			expect(names()).toHaveLength(3);
		});

		it('filters by description, and Escape clears it', async () => {
			render(JobList, { selectedId: null, onselect: vi.fn(), onrun: vi.fn() });
			const input = screen.getByLabelText('Filter jobs');
			await fireEvent.input(input, { target: { value: 'news' } });
			expect(names()).toHaveLength(1);
			await fireEvent.keyDown(input, { key: 'Escape' });
			screen.getByText('Morning headlines');
			expect(names().length).toBeGreaterThan(1);
		});

		it('says so when nothing matches', async () => {
			render(JobList, { selectedId: null, onselect: vi.fn(), onrun: vi.fn() });
			await fireEvent.input(screen.getByLabelText('Filter jobs'), {
				target: { value: 'zzz' }
			});
			screen.getByText('No jobs match.');
		});
	});

	describe('archived jobs', () => {
		const archivedPlan = { ...job, archived_at: 100 };

		beforeEach(() => {
			store.jobs = [archivedPlan, assets, coding, headlines];
		});

		it('hides an archived job and the jobs it started until Show archived is on', async () => {
			render(JobList, { selectedId: null, onselect: vi.fn(), onrun: vi.fn() });
			expect(screen.queryByText('Hangman plan')).toBeNull();
			screen.getByText('Morning headlines');

			await fireEvent.click(screen.getByRole('button', { name: 'Archived 1' }));
			const row = screen.getByText('Hangman plan').closest('.row')!;
			expect(row.classList.contains('archived')).toBe(true);
			expect(row.querySelector('.paused-tag')?.textContent).toBe('Archived');
		});

		it('keeps a running job in view, with the jobs above it', () => {
			runner.current = { jobId: 9, jobName: 'Hangman plan — coding', status: 'running' };
			render(JobList, { selectedId: 9, onselect: vi.fn(), onrun: vi.fn() });
			screen.getByText('Hangman plan');
			screen.getByText('Hangman plan — coding');
		});

		it('says so when every job is archived', () => {
			store.jobs = [archivedPlan];
			render(JobList, { selectedId: null, onselect: vi.fn(), onrun: vi.fn() });
			screen.getByText('Every job is archived.');
		});

		it('shows no toggle when nothing is archived', () => {
			store.jobs = [job];
			render(JobList, { selectedId: null, onselect: vi.fn(), onrun: vi.fn() });
			expect(screen.queryByRole('button', { name: /^Archived/ })).toBeNull();
		});
	});

	it('has a handle to resize the list', () => {
		render(JobList, { selectedId: null, onselect: vi.fn(), onrun: vi.fn() });
		screen.getByLabelText('Drag to resize');
	});
});

describe('JobList row menu', () => {
	beforeEach(() => {
		renderRowMenuHost();
	});

	const row = () => screen.getByText('Hangman plan').closest('.row')!;

	it('duplicates a job and selects the copy', async () => {
		const onselect = vi.fn();
		render(JobList, { selectedId: null, onselect, onrun: vi.fn() });
		await pickFromRowMenu(row(), 'Duplicate');
		expect(store.duplicateJob).toHaveBeenCalledWith(7);
		await vi.waitFor(() => expect(onselect).toHaveBeenCalledWith(11));
	});

	it('deletes a job after asking, and says so', async () => {
		store.jobs = [job, assets];
		const ondeleted = vi.fn();
		render(JobList, { selectedId: null, onselect: vi.fn(), onrun: vi.fn(), ondeleted });
		await pickFromRowMenu(row(), 'Delete…');
		screen.getByText(/The job it started will stay/);
		expect(store.deleteJob).not.toHaveBeenCalled();
		await fireEvent.click(screen.getByRole('button', { name: 'Delete job' }));
		expect(store.deleteJob).toHaveBeenCalledWith(7);
		await vi.waitFor(() => expect(ondeleted).toHaveBeenCalledWith(7));
	});

	it('renames a job in place and tells the tab', async () => {
		const onrenamed = vi.fn();
		const onselect = vi.fn();
		render(JobList, { selectedId: null, onselect, onrun: vi.fn(), onrenamed });
		await pickFromRowMenu(row(), 'Rename');
		const input = screen.getByRole('textbox', { name: 'Job name' }) as HTMLInputElement;
		expect(input.value).toBe('Hangman plan');
		await fireEvent.input(input, { target: { value: '  Snowman plan ' } });
		await fireEvent.keyDown(input, { key: 'Enter' });
		expect(store.renameJob).toHaveBeenCalledWith(7, 'Snowman plan');
		await vi.waitFor(() => expect(onrenamed).toHaveBeenCalledWith(7, 'Snowman plan'));
		// Typing in the box never opened the job.
		expect(onselect).not.toHaveBeenCalled();
	});

	it('leaves the name when a rename is cancelled or unchanged', async () => {
		render(JobList, { selectedId: null, onselect: vi.fn(), onrun: vi.fn() });
		await pickFromRowMenu(row(), 'Rename');
		let input = screen.getByRole('textbox', { name: 'Job name' });
		await fireEvent.input(input, { target: { value: 'Other' } });
		await fireEvent.keyDown(input, { key: 'Escape' });
		expect(screen.queryByRole('textbox', { name: 'Job name' })).toBeNull();
		await pickFromRowMenu(row(), 'Rename');
		input = screen.getByRole('textbox', { name: 'Job name' });
		await fireEvent.keyDown(input, { key: 'Enter' });
		expect(store.renameJob).not.toHaveBeenCalled();
	});

	it('says so when a rename fails', async () => {
		store.renameJob.mockResolvedValueOnce(false);
		const onrenamed = vi.fn();
		render(JobList, { selectedId: null, onselect: vi.fn(), onrun: vi.fn(), onrenamed });
		await pickFromRowMenu(row(), 'Rename');
		const input = screen.getByRole('textbox', { name: 'Job name' });
		await fireEvent.input(input, { target: { value: 'New' } });
		await fireEvent.keyDown(input, { key: 'Enter' });
		await vi.waitFor(() => expect(store.renameJob).toHaveBeenCalled());
		expect(onrenamed).not.toHaveBeenCalled();
	});

	it('archives a job', async () => {
		render(JobList, { selectedId: null, onselect: vi.fn(), onrun: vi.fn() });
		await pickFromRowMenu(row(), 'Archive');
		expect(store.setJobArchived).toHaveBeenCalledWith(7, true);
	});

	it('unarchives an archived job', async () => {
		store.jobs = [{ ...job, archived_at: 100 }];
		render(JobList, { selectedId: null, onselect: vi.fn(), onrun: vi.fn() });
		await fireEvent.click(screen.getByRole('button', { name: 'Archived 1' }));
		await pickFromRowMenu(row(), 'Unarchive');
		expect(store.setJobArchived).toHaveBeenCalledWith(7, false);
	});

	it("won't archive a scheduled job", async () => {
		store.jobs = [{ ...job, schedule_kind: 'daily' }];
		render(JobList, { selectedId: null, onselect: vi.fn(), onrun: vi.fn() });
		await fireEvent.contextMenu(row());
		const item = screen.getByRole('menuitem', { name: 'Archive' }) as HTMLButtonElement;
		expect(item.disabled).toBe(true);
		expect(item.title).toBe('Set its schedule to Manual first');
	});

	it("won't delete a running job, and runs one through the tab", async () => {
		store.jobs = [{ ...job, step_count: 2 }];
		runner.current = { jobId: 7, jobName: 'Hangman plan', status: 'running' };
		const onrun = vi.fn();
		render(JobList, { selectedId: null, onselect: vi.fn(), onrun });
		await fireEvent.contextMenu(row());
		expect((screen.getByRole('menuitem', { name: 'Delete…' }) as HTMLButtonElement).disabled).toBe(
			true
		);
		await fireEvent.click(screen.getByRole('menuitem', { name: 'Run now' }));
		expect(onrun).toHaveBeenCalledWith(7);
	});
});
