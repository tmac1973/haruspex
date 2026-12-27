<script lang="ts">
	import { onMount, untrack } from 'svelte';
	import JobList from '#lib/components/jobs/JobList.svelte';
	import JobEditor from '#lib/components/jobs/JobEditor.svelte';
	import JobRunView from '#lib/components/jobs/JobRunView.svelte';
	import JobRunHistory from '#lib/components/jobs/JobRunHistory.svelte';
	import JobRunDetail from '#lib/components/jobs/JobRunDetail.svelte';
	import LiveRunBar from '#lib/components/jobs/LiveRunBar.svelte';
	import UnsavedChangesDialog from '#lib/components/jobs/UnsavedChangesDialog.svelte';
	import { getJob, getJobs, isJobsLoaded, loadJobs } from '#lib/stores/jobs.svelte.ts';
	import {
		clearCurrentRun,
		enqueue,
		focusRun,
		getActiveRuns,
		getCurrentRun
	} from '#lib/agent/jobs/runner.svelte.ts';
	import { jobBackendOverride } from '#lib/agent/jobs/jobBackend.ts';
	import { setJobModelInView } from '#lib/stores/modelInView.svelte.ts';
	import {
		getPendingSelection,
		takePendingSelection,
		type JobDraft
	} from '#lib/stores/jobsTabSelection.svelte.ts';

	let selectedId = $state<number | 'new' | null>(null);
	/** What a new job starts from when a Home card asked for one; null for a blank one. */
	let draft = $state.raw<JobDraft | null>(null);
	/** Bumped per draft, so a second draft while New is open fills the editor again. */
	let draftSeq = $state(0);
	let selectedRunId = $state<number | null>(null);
	const currentRun = $derived(getCurrentRun());
	/**
	 * Whether the run view is showing. A live run no longer takes the pane:
	 * the view opens for a run started here, and when the bar is clicked;
	 * Hide and Close shut it. A run started elsewhere (chained, scheduled,
	 * drained from the queue) leaves it as it was, so a user watching one
	 * chain stage keeps watching the next and a user browsing keeps
	 * browsing. Arriving at the tab with a run going shows it, as before.
	 */
	let runViewOpen = $state(getCurrentRun() !== null);
	const showRunView = $derived(runViewOpen && currentRun !== null);
	const runLive = $derived(currentRun?.status === 'running');
	/** The job list, on a phone. */
	let listOpen = $state(false);
	const numericSelectedId = $derived(typeof selectedId === 'number' ? selectedId : null);

	/** What the editor exposes to this tab. See JobEditor's exported functions. */
	interface EditorApi {
		hasUnsavedChanges: () => boolean;
		isUntouchedDraft: () => boolean;
		saveNow: () => Promise<boolean>;
		takeName: (name: string) => void;
	}
	let editor = $state<EditorApi | null>(null);

	/** An action deferred behind the unsaved-changes prompt. */
	type PendingAction =
		| { kind: 'select'; id: number | 'new'; runId?: number | null; draft?: JobDraft }
		| { kind: 'run'; jobId: number };
	let pending = $state<PendingAction | null>(null);
	let savingPending = $state(false);

	onMount(() => {
		if (!isJobsLoaded()) {
			void loadJobs();
		}
		return () => setJobModelInView(null);
	});

	/**
	 * The selected job's model, for the header badge. Re-read when the
	 * selection changes and when the job is saved (a save reloads the list
	 * with a new `updated_at`).
	 */
	const selectedUpdatedAt = $derived(
		numericSelectedId === null
			? null
			: (getJobs().find((j) => j.id === numericSelectedId)?.updated_at ?? null)
	);
	$effect(() => {
		const id = numericSelectedId;
		void selectedUpdatedAt;
		if (id === null) {
			setJobModelInView(null);
			return;
		}
		let stale = false;
		void getJob(id).then((job) => {
			if (!stale) setJobModelInView(job ? (jobBackendOverride(job) ?? null) : null);
		});
		return () => {
			stale = true;
		};
	});

	/**
	 * Editor edits live in component state until Save writes them to the DB,
	 * and both running and navigating away read the DB — so either one
	 * silently used the stored version. Both now route through here.
	 */
	function guard(action: PendingAction): boolean {
		if (!editor?.hasUnsavedChanges()) return false;
		pending = action;
		return true;
	}

	function selectJob(id: number | 'new') {
		if (id === selectedId) {
			// Re-selecting the job you are on is how you get back to it from
			// the run view.
			runViewOpen = false;
			return;
		}
		if (guard({ kind: 'select', id })) return;
		applySelect(id);
	}

	function applySelect(id: number | 'new', runId: number | null = null, from?: JobDraft) {
		if (from) {
			draft = from;
			draftSeq++;
		} else if (selectedId !== id) draft = null;
		selectedId = id;
		selectedRunId = null;
		runViewOpen = false;
		if (runId === null) return;
		// The run view shows only runs this session holds; any other opens in detail.
		if (runId === getCurrentRun()?.id || getActiveRuns().some((r) => r.id === runId)) {
			focusRun(runId);
			runViewOpen = true;
		} else selectedRunId = runId;
	}

	// A job (and run) picked on a Home card, or a new job drafted there. Taken
	// on mount and whenever a new one arrives; unsaved editor changes still
	// ask first.
	$effect(() => {
		if (!getPendingSelection()) return;
		untrack(() => {
			const picked = takePendingSelection();
			if (!picked) return;
			if (picked.kind === 'draft') {
				// A newer draft replaces one nobody has touched (a model that
				// proposed a job twice); an edited one still asks.
				const replacing = editor?.isUntouchedDraft() ?? false;
				if (!replacing && guard({ kind: 'select', id: 'new', draft: picked.draft })) return;
				applySelect('new', null, picked.draft);
				return;
			}
			const action: PendingAction = { kind: 'select', id: picked.jobId, runId: picked.runId };
			if (picked.jobId !== selectedId && guard(action)) return;
			applySelect(picked.jobId, picked.runId);
		});
	});

	// A finished run whose job was deleted (from the list, the editor, a Home
	// card or the Remote control API) closes, rather than staying in view
	// beside a list that no longer has its job.
	$effect(() => {
		const run = currentRun;
		if (!run || run.status === 'running' || run.status === 'needs_input') return;
		if (!isJobsLoaded() || getJobs().some((j) => j.id === run.jobId)) return;
		untrack(() => {
			runViewOpen = false;
			clearCurrentRun();
		});
	});

	function clearSelection() {
		selectedId = null;
		selectedRunId = null;
	}

	function requestRun(jobId: number) {
		if (guard({ kind: 'run', jobId })) return;
		void startRun(jobId);
	}

	async function startRun(jobId: number, trigger: 'manual' | 'chained' = 'manual') {
		// Not blocked on a busy runner — the runner FIFO-queues behind the
		// active run, and the queue badge is the feedback for that.
		const runId = await enqueue(jobId, trigger);
		if (runId !== null) {
			selectedId = jobId;
			selectedRunId = null;
			runViewOpen = true;
		}
	}

	function applyPending() {
		const action = pending;
		pending = null;
		if (!action) return;
		if (action.kind === 'select') applySelect(action.id, action.runId ?? null, action.draft);
		else void startRun(action.jobId);
	}

	async function savePending() {
		if (!editor || savingPending) return;
		savingPending = true;
		try {
			const saved = await editor.saveNow();
			// A rejected save leaves the editor showing what is wrong; closing
			// the prompt is what lets the user see and fix it.
			if (saved) applyPending();
			else pending = null;
		} finally {
			savingPending = false;
		}
	}

	function selectRun(runId: number) {
		selectedRunId = runId;
	}

	function closeRunDetail() {
		selectedRunId = null;
	}
</script>

<div class="jobs-tab">
	<JobList
		bind:open={listOpen}
		{selectedId}
		onselect={selectJob}
		onrun={requestRun}
		ondeleted={(id) => {
			if (selectedId === id) clearSelection();
		}}
		onrenamed={(id, name) => {
			if (selectedId === id) editor?.takeName(name);
		}}
	/>
	<div class="center-pane">
		{#if runLive && !showRunView}
			<LiveRunBar onopen={() => (runViewOpen = true)} />
		{/if}
		{#if showRunView}
			<JobRunView ondone={() => (runViewOpen = false)} onhide={() => (runViewOpen = false)} />
		{:else if selectedRunId !== null}
			{#key selectedRunId}
				<JobRunDetail
					runId={selectedRunId}
					onclose={closeRunDetail}
					onresume={(jobId, trigger) => void startRun(jobId, trigger)}
				/>
			{/key}
		{:else if selectedId === null}
			<div class="empty-state">
				<h2>Jobs</h2>
				<p>
					Save a prompt (or a chain of prompts) and run it on demand or on a schedule. Each step
					runs in a fresh conversation against a working directory you choose — useful for recurring
					tasks like "summarize today's headlines and write them to a PDF" or "clean up the unread
					messages in this folder".
				</p>
				<p class="hint">
					Pick a job on the left to edit or view its history — or click <strong>+ New</strong> to create
					one.
				</p>
				<button type="button" class="show-list" onclick={() => (listOpen = true)}>
					Show the list
				</button>
			</div>
		{:else}
			{#key `${selectedId}:${draftSeq}`}
				<JobEditor
					bind:this={editor}
					jobId={selectedId}
					{draft}
					onsaved={(id) => (selectedId = id)}
					ondeleted={clearSelection}
					oncancel={clearSelection}
					onduplicated={(id) => (selectedId = id)}
				/>
			{/key}
		{/if}
	</div>
	{#if numericSelectedId !== null && !showRunView}
		<JobRunHistory
			jobId={numericSelectedId}
			{selectedRunId}
			onselect={selectRun}
			onrundeleted={(runId) => {
				if (selectedRunId === runId) selectedRunId = null;
			}}
			onallrunsdeleted={() => {
				selectedRunId = null;
			}}
		/>
	{/if}
</div>

<UnsavedChangesDialog
	open={pending !== null}
	saving={savingPending}
	saveLabel={pending?.kind === 'run' ? 'Save, then run' : 'Save and switch'}
	proceedLabel={pending?.kind === 'run' ? 'Run saved version' : 'Switch without saving'}
	proceedDetail={pending?.kind === 'run'
		? 'Runs the job as last saved — your edits are not used.'
		: 'Your edits are discarded.'}
	onsave={savePending}
	onproceed={applyPending}
	oncancel={() => (pending = null)}
/>

<style>
	.jobs-tab {
		flex: 1;
		min-height: 0;
		display: flex;
		overflow: hidden;
	}

	.center-pane {
		flex: 1;
		min-width: 0;
		display: flex;
		flex-direction: column;
		overflow: hidden;
	}

	.empty-state {
		flex: 1;
		display: flex;
		flex-direction: column;
		align-items: center;
		justify-content: center;
		color: var(--text-secondary);
		text-align: center;
		padding: 32px;
	}

	.empty-state h2 {
		margin: 0 0 8px 0;
		font-size: 1.2rem;
		color: var(--text-primary);
	}

	.empty-state p {
		margin: 0 0 12px 0;
		max-width: 520px;
		line-height: 1.5;
	}

	.empty-state p:last-of-type {
		margin-bottom: 0;
	}

	.show-list {
		display: none;
	}

	@media (max-width: 720px) {
		.jobs-tab {
			position: relative;
		}

		.empty-state {
			padding: 16px;
		}

		.show-list {
			display: block;
			margin-top: 16px;
			padding: 8px 14px;
			border: 1px solid var(--border);
			border-radius: 6px;
			background: var(--bg-secondary);
			color: var(--text-primary);
			cursor: pointer;
		}
	}
</style>
