import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, waitFor, within } from '@testing-library/svelte';
import { tick } from 'svelte';

const mocks = vi.hoisted(() => ({
	enqueue: vi.fn<(jobId: number, trigger: string) => Promise<number | null>>(async () => 1),
	currentRun: null as Record<string, unknown> | null,
	cancel: vi.fn(),
	clearCurrentRun: vi.fn(),
	// Signatures matter here: a bare `vi.fn()` types its calls as [], and the
	// assertions read back the job input the editor saved.
	updateJob: vi.fn<(id: number, input: { name: string }) => Promise<boolean>>(async () => true),
	replaceJobSteps: vi.fn<(jobId: number, steps: unknown[]) => Promise<boolean>>(async () => true),
	createJob: vi.fn(async () => 9),
	renameJob: vi.fn<(id: number, name: string) => Promise<boolean>>(async () => true)
}));

vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn() }));

vi.mock('#lib/agent/jobs/runner.svelte.ts', () => ({
	enqueue: mocks.enqueue,
	getCurrentRun: () => mocks.currentRun,
	getQueueDepth: () => 0,
	getPendingQueue: () => [],
	cancel: mocks.cancel,
	clearCurrentRun: mocks.clearCurrentRun,
	getActiveRuns: () =>
		mocks.currentRun && ['running', 'needs_input'].includes(mocks.currentRun.status as string)
			? [mocks.currentRun]
			: [],
	getActiveRunForJob: (jobId: number) =>
		mocks.currentRun?.jobId === jobId &&
		['running', 'needs_input'].includes(mocks.currentRun.status as string)
			? mocks.currentRun
			: null,
	isRunRunning: (id: number) =>
		mocks.currentRun?.id === id && mocks.currentRun?.status === 'running',
	focusRun: vi.fn(),
	getOneRunAtATime: () => false,
	setOneRunAtATime: vi.fn(),
	removeQueuedRun: vi.fn(),
	removeQueuedRunsForJob: vi.fn()
}));

const savedJob = {
	id: 7,
	name: 'Hangman plan',
	description: null,
	working_dir: '/home/tim/projects/hangman',
	job_type: 'research',
	schedule_kind: 'manual',
	schedule_config: null,
	type_config: null,
	model_advanced: null,
	model_remote_base_url: null,
	model_remote_api_key: null,
	model_remote_api_key_id: null,
	model_remote_model_id: null,
	model_remote_context_size: null,
	model_remote_vision_supported: null,
	step_count: 1,
	steps: [{ prompt: 'Summarize the news', deep_research: false }]
};

vi.mock('#lib/stores/jobs.svelte.ts', async (importOriginal) => {
	const actual = await importOriginal<typeof import('#lib/stores/jobs.svelte.ts')>();
	return {
		...actual,
		getJobs: () => [savedJob, { ...savedJob, id: 8, name: 'Other job' }],
		isJobsLoaded: () => true,
		loadJobs: vi.fn(),
		getJob: vi.fn(async () => savedJob),
		updateJob: mocks.updateJob,
		replaceJobSteps: mocks.replaceJobSteps,
		createJob: mocks.createJob,
		renameJob: mocks.renameJob,
		deleteJob: vi.fn(async () => true)
	};
});

import JobsTab from './JobsTab.svelte';
import { pickFromRowMenu, renderRowMenuHost } from '#lib/testing/rowMenu.ts';
import {
	_resetForTests as resetSelection,
	getPendingSelection,
	newJobDraft,
	selectJob
} from '#lib/stores/jobsTabSelection.svelte.ts';

/**
 * A saved job opens at its type's section, one section at a time; open
 * Basics and find the name field.
 */
async function showName(name: string) {
	await fireEvent.click(await screen.findByText('Basics'));
	return screen.findByDisplayValue(name);
}

/** Open job 7 in the editor and type into its name field, leaving it dirty. */
async function openAndEdit() {
	render(JobsTab);
	await fireEvent.click(screen.getByText('Hangman plan'));
	const nameInput = await showName('Hangman plan');
	// The baseline is captured a tick after load; edit once it exists.
	await tick();
	await fireEvent.input(nameInput, { target: { value: 'Hangman plan v2' } });
	// The editor counts the edit as unsaved: Duplicate waits for a save.
	const duplicate = screen.getByRole('button', { name: 'Duplicate' }) as HTMLButtonElement;
	await waitFor(() => expect(duplicate.disabled).toBe(true));
	return nameInput;
}

beforeEach(() => {
	vi.clearAllMocks();
	resetSelection();
	mocks.currentRun = null;
	mocks.enqueue.mockResolvedValue(1);
});

/**
 * Editor state lives in the component until Save writes it to the DB, and the
 * run path reads the DB — so clicking a job's run arrow mid-edit silently ran
 * the version the user thought they had just changed.
 */
describe('JobsTab — running a job with unsaved edits', () => {
	it('prompts instead of running the stored version', async () => {
		await openAndEdit();

		await fireEvent.click(screen.getAllByTitle('Run now')[0]);

		await screen.findByText('Unsaved changes');
		expect(mocks.enqueue).not.toHaveBeenCalled();
	});

	it('saves first when asked, then runs', async () => {
		await openAndEdit();
		await fireEvent.click(screen.getAllByTitle('Run now')[0]);

		await fireEvent.click(await screen.findByText('Save, then run'));

		await waitFor(() => expect(mocks.updateJob).toHaveBeenCalled());
		// The edit reached the DB before the run was queued.
		expect(mocks.updateJob.mock.calls[0][1].name).toBe('Hangman plan v2');
		await waitFor(() => expect(mocks.enqueue).toHaveBeenCalledWith(7, 'manual'));
	});

	it('runs the stored version when that is what the user picks', async () => {
		await openAndEdit();
		await fireEvent.click(screen.getAllByTitle('Run now')[0]);

		await fireEvent.click(await screen.findByText('Run saved version'));

		await waitFor(() => expect(mocks.enqueue).toHaveBeenCalledWith(7, 'manual'));
		expect(mocks.updateJob).not.toHaveBeenCalled();
	});

	it('does nothing at all on Cancel', async () => {
		await openAndEdit();
		await fireEvent.click(screen.getAllByTitle('Run now')[0]);

		// The editor has a Cancel button of its own — scope to the dialog.
		const dialog = await screen.findByRole('dialog');
		await fireEvent.click(within(dialog).getByText('Cancel'));

		expect(mocks.enqueue).not.toHaveBeenCalled();
		expect(mocks.updateJob).not.toHaveBeenCalled();
		// Still editing, edits intact.
		screen.getByDisplayValue('Hangman plan v2');
	});

	it('runs straight away when there is nothing unsaved', async () => {
		render(JobsTab);
		await fireEvent.click(screen.getByText('Hangman plan'));
		await showName('Hangman plan');

		await fireEvent.click(screen.getAllByTitle('Run now')[0]);

		await waitFor(() => expect(mocks.enqueue).toHaveBeenCalledWith(7, 'manual'));
		expect(screen.queryByText('Unsaved changes')).toBeNull();
	});
});

describe('JobsTab — switching jobs with unsaved edits', () => {
	it('prompts rather than dropping the edits silently', async () => {
		await openAndEdit();

		await fireEvent.click(screen.getByText('Other job'));

		await screen.findByText('Unsaved changes');
		// Still on the job being edited.
		screen.getByDisplayValue('Hangman plan v2');
	});

	it('switches after saving when asked', async () => {
		await openAndEdit();
		await fireEvent.click(screen.getByText('Other job'));

		await fireEvent.click(await screen.findByText('Save and switch'));

		await waitFor(() => expect(mocks.updateJob).toHaveBeenCalled());
		expect(mocks.updateJob.mock.calls[0][1].name).toBe('Hangman plan v2');
	});

	it('discards the edits when the user says so', async () => {
		await openAndEdit();
		await fireEvent.click(screen.getByText('Other job'));

		await fireEvent.click(await screen.findByText('Switch without saving'));

		await waitFor(() => expect(screen.queryByText('Unsaved changes')).toBeNull());
		expect(mocks.updateJob).not.toHaveBeenCalled();
	});
});

describe('JobsTab — renaming from the list', () => {
	it('gives the open editor the new name without counting it as an edit', async () => {
		renderRowMenuHost();
		render(JobsTab);
		await fireEvent.click(screen.getByText('Hangman plan'));
		await showName('Hangman plan');
		await tick();
		const row = document.querySelector('.job-list .row')!;
		await pickFromRowMenu(row, 'Rename');
		const box = screen.getByRole('textbox', { name: 'Job name' });
		await fireEvent.input(box, { target: { value: 'Snowman plan' } });
		await fireEvent.keyDown(box, { key: 'Enter' });

		expect(mocks.renameJob).toHaveBeenCalledWith(7, 'Snowman plan');
		await screen.findByDisplayValue('Snowman plan');
		// Saved, so nothing waits for a save.
		const duplicate = screen.getByRole('button', { name: 'Duplicate' }) as HTMLButtonElement;
		expect(duplicate.disabled).toBe(false);
	});
});

/**
 * The run view owns the centre pane while a run is live, so a selection made
 * during one highlighted a row and changed nothing the user could see.
 */
/** A live run of job 8, in the shape the run view reads. */
function liveRun(status = 'running') {
	return {
		id: 50,
		jobId: 8,
		jobName: 'Other job',
		jobType: 'research',
		contextSize: 0,
		environment: {},
		steps: [],
		currentStepIndex: 0,
		status,
		error: null,
		waitingForSlot: false,
		startedAt: Date.now(),
		finishedAt: null
	};
}

/**
 * A live run used to take the centre pane and lock the list, so the only way
 * to look at anything else was to cancel it.
 */
describe('JobsTab — browsing while a run is live', () => {
	it('opens on the live run when you arrive with one going', () => {
		mocks.currentRun = liveRun();
		render(JobsTab);
		screen.getByRole('button', { name: 'Hide' });
	});

	it('shows the job you pick, with a bar back to the run, without cancelling it', async () => {
		mocks.currentRun = liveRun();
		render(JobsTab);
		await fireEvent.click(screen.getByText('Hangman plan'));
		await showName('Hangman plan');
		screen.getByText(/Running:/);
		expect(mocks.cancel).not.toHaveBeenCalled();

		await fireEvent.click(screen.getByTitle('Show the live run'));
		screen.getByRole('button', { name: 'Hide' });
	});

	it('Hide goes back to your jobs and leaves the run going', async () => {
		mocks.currentRun = liveRun();
		render(JobsTab);
		await fireEvent.click(screen.getByRole('button', { name: 'Hide' }));
		expect(screen.queryByRole('button', { name: 'Hide' })).toBeNull();
		screen.getByText(/Running:/);
		expect(mocks.cancel).not.toHaveBeenCalled();
	});

	it('creates a job while a run is live', async () => {
		mocks.currentRun = liveRun();
		render(JobsTab);
		await fireEvent.click(screen.getByText('+ New'));
		await screen.findByRole('combobox', { name: /job type/i });
	});

	it('shows a finished run until Close, with no "Running" bar', () => {
		mocks.currentRun = liveRun('succeeded');
		render(JobsTab);
		screen.getByRole('button', { name: 'Close' });
		expect(screen.queryByText(/Running:/)).toBeNull();
	});

	it("closes a finished run whose job was deleted, so it doesn't outlive the job", async () => {
		mocks.currentRun = { ...liveRun('cancelled'), jobId: 99 };
		render(JobsTab);
		await waitFor(() => expect(mocks.clearCurrentRun).toHaveBeenCalled());
		expect(screen.queryByRole('button', { name: 'Close' })).toBeNull();
	});

	it('keeps a finished run in view while its job is still there', async () => {
		mocks.currentRun = liveRun('cancelled');
		render(JobsTab);
		await tick();
		screen.getByRole('button', { name: 'Close' });
		expect(mocks.clearCurrentRun).not.toHaveBeenCalled();
	});

	it('marks the running job in the editor and keeps it from being deleted', async () => {
		mocks.currentRun = { ...liveRun(), jobId: 7, jobName: 'Hangman plan' };
		render(JobsTab);
		await fireEvent.click(screen.getByRole('button', { name: 'Hide' }));
		// The bar names the job too; click its row in the list.
		const list = document.querySelector('.job-list') as HTMLElement;
		await fireEvent.click(within(list).getByText('Hangman plan'));
		await screen.findByText('Basics');
		screen.getByText('This job is running. Changes apply to its next run.');
		expect((screen.getByRole('button', { name: 'Delete' }) as HTMLButtonElement).disabled).toBe(
			true
		);
	});
});

/**
 * One section is open at a time, so a required field can sit in a folded
 * one. Its header says so before Save, and a refused Save says it again.
 */
describe('JobsTab — required fields', () => {
	it('badges the sections that still need something, then opens the first on Save', async () => {
		render(JobsTab);
		await fireEvent.click(screen.getByRole('button', { name: '+ New' }));
		// A new research job: no name (Basics) and no step prompt (Steps).
		expect(await screen.findAllByText('1 required')).toHaveLength(2);

		await fireEvent.click(screen.getByText('Steps'));
		expect(screen.queryByRole('combobox', { name: /job type/i })).toBeNull();

		await fireEvent.click(screen.getByRole('button', { name: 'Save' }));

		expect(await screen.findAllByText('1 missing')).toHaveLength(2);
		screen.getByRole('combobox', { name: /job type/i });
		screen.getByText('Name is required.');
	});
});

/**
 * A scheduled fire of an interactive type parks the run on its first question
 * with nobody there to answer it, holding the runner. Those types have no
 * schedule at all, so the field is hidden rather than disabled.
 */
describe('JobsTab — schedules on types that interview the user', () => {
	/** The schedule lives in the collapsed "Where & when" section. */
	async function openWhereSection() {
		await fireEvent.click(await screen.findByText('Where & when'));
	}

	it('offers a schedule for a research job', async () => {
		render(JobsTab);
		await fireEvent.click(screen.getByText('Hangman plan'));
		await openWhereSection();

		screen.getByText('Schedule');
	});

	it('hides it for guided planning, and says why', async () => {
		render(JobsTab);
		await fireEvent.click(screen.getByRole('button', { name: '+ New' }));
		await openWhereSection();
		screen.getByText('Schedule');

		// One section open at a time: back to Basics for the type, then here.
		await fireEvent.click(screen.getByText('Basics'));
		const typeSelect = screen.getByRole('combobox', { name: /job type/i });
		await fireEvent.change(typeSelect, { target: { value: 'guided_planning' } });
		await openWhereSection();

		await waitFor(() => expect(screen.queryByText('Schedule')).toBeNull());
		screen.getByText(/only run when you start them/);
	});
});

/** A Home card picks a job or run, then switches to this tab. */
describe('JobsTab — a selection made from Home', () => {
	it('opens a past run in its detail view', async () => {
		selectJob(7, 31);
		render(JobsTab);
		await screen.findByText('Run #31');
	});

	it('opens the live run in the run view', async () => {
		mocks.currentRun = { ...liveRun(), id: 50 };
		render(JobsTab);
		await fireEvent.click(screen.getByRole('button', { name: 'Hide' }));
		selectJob(8, 50);
		await screen.findByRole('button', { name: 'Hide' });
	});

	it('opens the job alone when no run is given', async () => {
		render(JobsTab);
		selectJob(7);
		await showName('Hangman plan');
	});

	it('opens a drafted new job filled in and unsaved', async () => {
		render(JobsTab);
		newJobDraft({
			jobType: 'guided_planning',
			name: 'octocat/app#42',
			workingDir: '/home/me/app',
			config: { initial_description: 'Crash on start\n\nIt crashes.' }
		});
		await screen.findByDisplayValue(/^Crash on start\s+It crashes\.$/);
		await showName('octocat/app#42');
		expect(screen.getByRole('combobox', { name: /job type/i })).toHaveProperty(
			'value',
			'guided_planning'
		);
		expect(mocks.createJob).not.toHaveBeenCalled();

		// Nothing is saved, so leaving asks first.
		await fireEvent.click(screen.getByText('Hangman plan'));
		await screen.findByText('Unsaved changes');
	});

	it('replaces an untouched draft with a newer one without asking', async () => {
		render(JobsTab);
		newJobDraft({ jobType: 'research', name: 'First draft', workingDir: '', config: {} });
		await showName('First draft');
		newJobDraft({ jobType: 'research', name: 'Second draft', workingDir: '', config: {} });
		await waitFor(() => expect(screen.queryByDisplayValue('First draft')).toBeNull());
		await showName('Second draft');
		expect(screen.queryByText('Unsaved changes')).toBeNull();
	});

	it('asks before a newer draft replaces an edited one', async () => {
		render(JobsTab);
		newJobDraft({ jobType: 'research', name: 'First draft', workingDir: '', config: {} });
		const nameInput = await showName('First draft');
		await fireEvent.input(nameInput, { target: { value: 'First draft, edited' } });
		newJobDraft({ jobType: 'research', name: 'Second draft', workingDir: '', config: {} });
		await screen.findByText('Unsaved changes');
		screen.getByDisplayValue('First draft, edited');
	});

	it('keeps only the last thing asked for', () => {
		newJobDraft({ jobType: 'research', name: 'x', workingDir: '', config: {} });
		selectJob(7);
		expect(getPendingSelection()).toEqual({ kind: 'job', jobId: 7, runId: null });
	});

	it('asks first when the editor has unsaved changes', async () => {
		await openAndEdit();
		selectJob(8, 12);
		await screen.findByText('Unsaved changes');
		expect(screen.queryByText('Run #12')).toBeNull();

		await fireEvent.click(screen.getByText('Switch without saving'));
		await screen.findByText('Run #12');
	});
});
