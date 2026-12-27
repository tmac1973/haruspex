<script lang="ts" module>
	import { SvelteSet } from 'svelte/reactivity';

	/**
	 * Which jobs show the jobs they started. Module state, so it outlives a
	 * trip to another tab; not saved, so a restart starts tidy.
	 */
	const openIds = new SvelteSet<number>();

	/** "Show archived": module state like `openIds`, off after a restart. */
	let showArchived = $state(false);

	/** Test-only: close every parent again and hide archived jobs. */
	export function _resetForTests(): void {
		openIds.clear();
		showArchived = false;
	}
</script>

<script lang="ts">
	import {
		deleteJob,
		duplicateJob,
		getJobs,
		renameJob,
		setJobArchived,
		storedScheduleLabel,
		type JobSummary
	} from '#lib/stores/jobs.svelte.ts';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import PhoneRail from '#lib/components/PhoneRail.svelte';
	import { rowMenu } from '#lib/actions/rowMenu.ts';
	import type { RowMenuItem } from '#lib/stores/rowMenu.svelte.ts';
	import { showToast } from '#lib/stores/toasts.svelte.ts';
	import { focusOnMount } from '#lib/utils/focusOnMount.ts';
	import {
		getActiveRuns,
		getOneRunAtATime,
		getPendingQueue,
		getQueueDepth,
		setOneRunAtATime
	} from '#lib/agent/jobs/runner.svelte.ts';
	import {
		ensureTypeAvailabilityLoaded,
		getJobType,
		isJobTypeAvailable
	} from '#lib/agent/jobs/types/index.ts';
	import { activatable } from '#lib/actions/activatable.ts';
	import { ownedJobIds } from '#lib/home/cardJobs.ts';
	import { isHomeCardsLoaded, loadHomeCards } from '#lib/stores/homeCards.svelte.ts';
	import { startDragResize } from '#lib/utils/dragResize.ts';
	import { getSettings, updateSettings } from '#lib/stores/settings.ts';
	import { pausedByLean } from '#lib/agent/jobs/types/lean.ts';
	import {
		ancestorIds,
		buildJobTree,
		containsJob,
		filterJobTree,
		flattenJobTree,
		isArchived,
		withoutArchived,
		type JobNode
	} from '#lib/components/jobs/jobTree.ts';

	void ensureTypeAvailabilityLoaded();

	interface Props {
		selectedId: number | 'new' | null;
		onselect: (id: number | 'new') => void;
		/** Asks the tab to run this job — it may prompt about unsaved edits first. */
		onrun: (jobId: number) => void;
		/** A job deleted from its row menu. */
		ondeleted?: (jobId: number) => void;
		/** A job renamed from its row menu, so an open editor can take the name. */
		onrenamed?: (jobId: number, name: string) => void;
		/**
		 * Open over the job, on a phone: there it is closed behind a strip, and
		 * closes once a job is picked or run. A wide window always shows it.
		 */
		open?: boolean;
	}

	let {
		selectedId,
		onselect,
		onrun,
		ondeleted = () => {},
		onrenamed = () => {},
		open: listOpen = $bindable(false)
	}: Props = $props();

	function select(id: number | 'new'): void {
		onselect(id);
		listOpen = false;
	}

	function run(id: number): void {
		onrun(id);
		listOpen = false;
	}

	const runningRuns = $derived(getActiveRuns().filter((r) => r.status === 'running'));
	const running = $derived(runningRuns.length > 0);
	const runningJobIds = $derived(new Set(runningRuns.map((r) => r.jobId)));
	const oneAtATime = $derived(getOneRunAtATime());
	/** The badge's tooltip: what is running and what waits, in order. */
	const queueTitle = $derived.by(() => {
		const lines: string[] = [];
		for (const r of runningRuns) lines.push(`Running: ${r.jobName}`);
		getPendingQueue().forEach((q, i) => lines.push(`${i + 1}. ${q.jobName}`));
		return lines.join('\n');
	});
	const queueDepth = $derived(getQueueDepth());

	function handleRun(e: MouseEvent, jobId: number) {
		e.stopPropagation();
		// Enqueueing is the tab's job: it holds the editor's unsaved-changes
		// state, and running the stored job while newer values sit unsaved in
		// the form is the bug this indirection exists to prevent.
		run(jobId);
	}

	const jobs = $derived(getJobs());

	/** Why a job can't run now, or null when it can. */
	function runBlocker(job: JobSummary): string | null {
		if (!isJobTypeAvailable(job.job_type)) return 'This job type is not available on this platform';
		if (job.step_count === 0 && getJobType(job.job_type)?.hasPlannedSteps !== false)
			return 'This job has no steps yet';
		return null;
	}

	let deleting = $state<JobSummary | null>(null);
	const deletingStarted = $derived(
		deleting ? jobs.filter((j) => j.parent_job_id === deleting?.id).length : 0
	);

	function menuItems(job: JobSummary): RowMenuItem[] {
		const blocker = runBlocker(job);
		const isRunning = runningJobIds.has(job.id);
		return [
			{ label: 'Rename', run: () => startRename(job) },
			{
				label: 'Run now',
				disabled: blocker !== null,
				title:
					blocker ??
					(pausedByLean(job.job_type)
						? 'Turn off lean mode in Settings → General to run this'
						: undefined),
				run: () => run(job.id)
			},
			{
				label: 'Duplicate',
				title: 'A copy of this job, without its run history',
				run: () => void duplicate(job.id)
			},
			!isArchived(job)
				? {
						label: 'Archive',
						disabled: isRunning || job.schedule_kind !== 'manual',
						title: isRunning
							? 'Cancel or finish its run first'
							: job.schedule_kind !== 'manual'
								? 'Set its schedule to Manual first'
								: 'Hide it, and the jobs it started, until Show archived is on',
						run: () => void archive(job, true)
					}
				: { label: 'Unarchive', run: () => void archive(job, false) },
			{
				label: 'Delete…',
				danger: true,
				disabled: isRunning,
				title: isRunning ? 'Cancel or finish its run first' : undefined,
				run: () => (deleting = job)
			}
		];
	}

	let renamingId = $state<number | null>(null);
	let renameText = $state('');

	function startRename(job: JobSummary): void {
		renamingId = job.id;
		renameText = job.name;
	}

	async function finishRename(): Promise<void> {
		const id = renamingId;
		const name = renameText.trim();
		renamingId = null;
		const job = jobs.find((j) => j.id === id);
		if (id === null || !job || !name || name === job.name) return;
		if (await renameJob(id, name)) onrenamed(id, name);
		else showToast("Couldn't rename the job.", { kind: 'error' });
	}

	async function duplicate(id: number): Promise<void> {
		const copy = await duplicateJob(id);
		if (copy === null) showToast("Couldn't duplicate the job.", { kind: 'error' });
		else select(copy);
	}

	async function archive(job: JobSummary, archived: boolean): Promise<void> {
		if (!(await setJobArchived(job.id, archived))) {
			showToast(archived ? "Couldn't archive the job." : "Couldn't unarchive the job.", {
				kind: 'error'
			});
		} else if (archived && !showArchived) {
			showToast(`Archived "${job.name}".`, {
				actionLabel: 'Undo',
				onAction: () => void setJobArchived(job.id, false)
			});
		}
	}

	async function confirmDelete(): Promise<void> {
		const job = deleting;
		deleting = null;
		if (!job) return;
		if (await deleteJob(job.id)) ondeleted(job.id);
		else showToast("Couldn't delete the job.", { kind: 'error' });
	}
	// Jobs a Home card made, badged so they aren't mistaken for the user's own.
	const homeJobs = $derived(ownedJobIds());
	$effect(() => {
		if (!isHomeCardsLoaded()) void loadHomeCards();
	});

	let query = $state('');
	const typeLabel = (job: JobSummary) => {
		const def = getJobType(job.job_type);
		return `${def?.badgeLabel ?? ''} ${job.job_type.replace(/_/g, ' ')}`;
	};
	const archivedCount = $derived(jobs.filter(isArchived).length);
	const listed = $derived(showArchived ? jobs : withoutArchived(jobs, runningJobIds));
	const tree = $derived(buildJobTree(listed));
	const rows = $derived(
		flattenJobTree(filterJobTree(tree, query, typeLabel), (id) => openIds.has(id))
	);

	// A selected job is never hidden inside a closed parent: open the way
	// down to it, whether it was clicked, duplicated or just started.
	$effect(() => {
		if (typeof selectedId !== 'number') return;
		for (const id of ancestorIds(jobs, selectedId)) openIds.add(id);
	});

	const dayFormat = new Intl.DateTimeFormat(undefined, { month: 'short', day: 'numeric' });

	/**
	 * A started job's day (one planning job's runs leave several jobs of the
	 * same name), and how many jobs a closed parent holds.
	 */
	function extraMeta(node: JobNode, open: boolean): string {
		let out = '';
		if (node.job.parent_run_id !== null) out += ` · ${dayFormat.format(node.job.created_at)}`;
		if (node.children.length > 0 && !open) out += ` · ${node.descendants} started`;
		return out;
	}

	function toggleOpen(id: number) {
		if (openIds.has(id)) openIds.delete(id);
		else openIds.add(id);
	}

	function onSearchKeydown(e: KeyboardEvent) {
		if (e.key === 'Escape' && query) {
			e.stopPropagation();
			query = '';
		}
	}

	const MIN_WIDTH = 200;
	const MAX_WIDTH = 520;
	const clampWidth = (w: number) => Math.max(MIN_WIDTH, Math.min(MAX_WIDTH, w));
	let width = $state(clampWidth(getSettings().jobsSidebarWidth));

	function startResize(event: MouseEvent) {
		startDragResize(event, {
			width,
			widens: 'right',
			clamp: clampWidth,
			onResize: (w) => (width = w),
			onDone: (w) => updateSettings({ jobsSidebarWidth: w })
		});
	}
</script>

<PhoneRail name="Jobs" label="Show jobs" onopen={() => (listOpen = true)} />
<div class="job-list" class:open={listOpen} style="width: {width}px">
	<div class="header">
		<div class="header-left">
			<span class="title">Jobs</span>
			{#if running || queueDepth > 0}
				<span class="queue-badge" title={queueTitle}>
					{#if running}{runningRuns.length} running{/if}{#if running && queueDepth > 0}
						·
					{/if}{#if queueDepth > 0}{queueDepth} queued{/if}
				</span>
			{/if}
		</div>
		<button
			type="button"
			class="one-btn"
			aria-pressed={oneAtATime}
			aria-label="One run at a time"
			title={oneAtATime
				? 'One run at a time: on. Your runs wait for the one before, even when the model has room. Click to let them run side by side.'
				: 'One run at a time: off. Runs start side by side when the model has room. Click to turn on, for benchmarks.'}
			onclick={() => setOneRunAtATime(!oneAtATime)}
		>
			1×
		</button>
		<button
			type="button"
			class="new-btn"
			class:active={selectedId === 'new'}
			title="Create a new job"
			onclick={() => select('new')}
		>
			+ New
		</button>
		<button
			type="button"
			class="hide-btn"
			title="Hide jobs"
			aria-label="Hide jobs"
			onclick={() => (listOpen = false)}
		>
			‹
		</button>
	</div>
	{#if jobs.length > 0}
		<div class="search">
			<input
				type="search"
				placeholder="Filter jobs"
				aria-label="Filter jobs"
				title="Matches name, description and type"
				bind:value={query}
				onkeydown={onSearchKeydown}
			/>
			{#if archivedCount > 0 || showArchived}
				<button
					type="button"
					class="archived-btn"
					aria-pressed={showArchived}
					title={showArchived ? 'Hide archived jobs' : 'Show archived jobs'}
					onclick={() => (showArchived = !showArchived)}
				>
					Archived {archivedCount}
				</button>
			{/if}
		</div>
	{/if}
	<div class="rows">
		{#if jobs.length === 0}
			<div class="empty">
				No jobs yet. Click <strong>+ New</strong> to create one.
			</div>
		{:else if rows.length === 0}
			<div class="empty">
				{listed.length === 0 ? 'Every job is archived.' : 'No jobs match.'}
			</div>
		{:else}
			{#each rows as { node, depth, open } (node.job.id)}
				{@const job = node.job}
				{@const def = getJobType(job.job_type)}
				{@const hasChildren = node.children.length > 0}
				{@const paused = pausedByLean(job.job_type)}
				<div
					class="row"
					class:paused
					class:archived={isArchived(job)}
					class:selected={selectedId === job.id}
					class:child={depth > 0}
					style="padding-left: {6 + depth * 16}px"
					role="button"
					tabindex="0"
					title={job.parent_run_id !== null
						? `Started by run ${job.parent_run_id}. Right-click to rename, run, duplicate, archive or delete.`
						: 'Right-click to rename, run, duplicate, archive or delete'}
					use:activatable={() => select(job.id)}
					use:rowMenu={() => menuItems(job)}
				>
					{#if hasChildren}
						<button
							type="button"
							class="toggle"
							data-no-activate
							aria-expanded={open}
							aria-label={open ? 'Hide the jobs it started' : 'Show the jobs it started'}
							title={`${node.descendants} job${node.descendants === 1 ? '' : 's'} started by this one`}
							disabled={node.viaDescendant}
							onclick={() => toggleOpen(job.id)}
						>
							<span class="chevron" class:open>›</span>
						</button>
					{:else}
						<span class="toggle-space"></span>
					{/if}
					<div class="row-main">
						{#if renamingId === job.id}
							<input
								class="rename"
								type="text"
								aria-label="Job name"
								data-no-activate
								use:focusOnMount
								bind:value={renameText}
								onblur={() => void finishRename()}
								onkeydown={(e) => {
									if (e.key === 'Enter') {
										e.preventDefault();
										void finishRename();
									} else if (e.key === 'Escape') {
										e.stopPropagation();
										renamingId = null;
									}
								}}
							/>
						{/if}
						<span class="name" hidden={renamingId === job.id}>
							{#if runningJobIds.has(job.id)}
								<span class="running-dot" role="img" aria-label="Running" title="Running"></span>
							{:else if !open && [...runningJobIds].some((id) => containsJob(node, id))}
								<span
									class="running-dot hollow"
									role="img"
									aria-label="A job it started is running"
									title="A job it started is running"
								></span>
							{/if}
							{job.name}
							<span class="badge {def?.badgeTone ?? ''}">{def?.badgeLabel ?? job.job_type}</span>
							{#if homeJobs.has(job.id)}
								<span class="badge" title="A Home card made this job and shows its results">
									Home
								</span>
							{/if}
							{#if isArchived(job)}
								<span class="paused-tag" title="Right-click to unarchive">Archived</span>
							{/if}
							{#if paused}
								<span
									class="paused-tag"
									title="Lean mode runs research jobs alone. Turn it off in Settings → General to run this."
								>
									Paused by lean mode
								</span>
							{/if}
						</span>
						<span class="meta">
							{storedScheduleLabel(job.schedule_kind, job.schedule_config)}{def?.listMeta?.(job) ??
								''}{extraMeta(node, open)}
						</span>
					</div>
					<button
						type="button"
						class="job-run-btn"
						data-no-activate
						title={paused
							? 'Turn off lean mode in Settings → General to run this'
							: !isJobTypeAvailable(job.job_type)
								? 'This job type is not available on this platform'
								: running
									? 'Run now, or after the current run finishes'
									: 'Run now'}
						disabled={(job.step_count === 0 && def?.hasPlannedSteps !== false) ||
							!isJobTypeAvailable(job.job_type)}
						onclick={(e) => handleRun(e, job.id)}
					>
						▶
					</button>
				</div>
			{/each}
		{/if}
	</div>
	<button
		class="resize-handle"
		onmousedown={startResize}
		aria-label="Drag to resize"
		title="Drag to resize"
	></button>
</div>

<ConfirmDialog
	open={deleting !== null}
	title="Delete job?"
	message={deleting
		? `Delete job "${deleting.name}" and its run history? This cannot be undone.` +
			(deletingStarted > 0
				? ` The ${deletingStarted === 1 ? 'job' : `${deletingStarted} jobs`} it started will stay.`
				: '')
		: ''}
	confirmLabel="Delete job"
	onconfirm={() => void confirmDelete()}
	oncancel={() => (deleting = null)}
/>

<style>
	.running-dot {
		display: inline-block;
		width: 7px;
		height: 7px;
		margin-right: 4px;
		border-radius: 50%;
		background: var(--accent);
		vertical-align: middle;
	}

	.running-dot.hollow {
		background: transparent;
		border: 1.5px solid var(--accent);
		box-sizing: border-box;
	}

	.job-list {
		position: relative;
		flex-shrink: 0;
		border-right: 1px solid var(--border);
		display: flex;
		flex-direction: column;
		background: var(--bg-secondary);
	}

	.header {
		display: flex;
		justify-content: space-between;
		align-items: center;
		gap: 8px;
		padding: 10px 12px;
		border-bottom: 1px solid var(--border);
	}

	.header-left {
		display: flex;
		align-items: center;
		gap: 8px;
		min-width: 0;
	}

	.queue-badge {
		font-size: 0.68rem;
		padding: 1px 6px;
		border-radius: 999px;
		background: color-mix(in srgb, var(--accent) 18%, transparent);
		border: 1px solid var(--accent);
		color: var(--accent);
		white-space: nowrap;
		text-transform: uppercase;
		letter-spacing: 0.04em;
	}

	.title {
		font-size: 0.78rem;
		text-transform: uppercase;
		letter-spacing: 0.06em;
		color: var(--text-secondary);
		font-weight: 600;
	}

	.new-btn {
		padding: 4px 10px;
		font-size: 0.78rem;
		border: 1px solid var(--border);
		background: var(--bg-primary);
		color: var(--text-primary);
		border-radius: 4px;
		cursor: pointer;
	}

	.new-btn:hover {
		border-color: var(--text-secondary);
	}

	.new-btn.active {
		background: var(--accent);
		color: var(--accent-contrast);
		border-color: var(--accent);
	}

	/* Next to New: the header's other side is the title and the queue. */
	.one-btn {
		margin-left: auto;
		padding: 4px 6px;
		font-size: 0.78rem;
		border: 1px solid var(--border);
		background: var(--bg-primary);
		color: var(--text-secondary);
		border-radius: 4px;
		cursor: pointer;
	}

	.one-btn:hover {
		border-color: var(--text-secondary);
	}

	.one-btn[aria-pressed='true'] {
		background: var(--accent-soft);
		color: var(--text-primary);
		border-color: var(--accent);
	}

	.search {
		padding: 8px 12px;
		border-bottom: 1px solid var(--border);
	}

	.search {
		display: flex;
		gap: 6px;
	}

	.search input {
		flex: 1;
		min-width: 0;
		width: 100%;
		box-sizing: border-box;
		padding: 4px 8px;
		font-size: 0.82rem;
		border: 1px solid var(--border);
		border-radius: 4px;
		background: var(--bg-primary);
		color: var(--text-primary);
	}

	.search input:focus {
		outline: none;
		border-color: var(--accent);
	}

	.archived-btn {
		flex-shrink: 0;
		padding: 2px 8px;
		font-size: 0.75rem;
		border: 1px solid var(--border);
		background: var(--bg-primary);
		color: var(--text-secondary);
		border-radius: 4px;
		cursor: pointer;
		white-space: nowrap;
	}

	.archived-btn:hover {
		border-color: var(--text-secondary);
	}

	.archived-btn[aria-pressed='true'] {
		background: var(--accent-soft);
		color: var(--text-primary);
		border-color: var(--accent);
	}

	.resize-handle {
		position: absolute;
		right: -3px;
		top: 0;
		bottom: 0;
		width: 6px;
		background: transparent;
		border: 0;
		padding: 0;
		cursor: col-resize;
		z-index: 5;
	}

	.resize-handle:hover,
	.resize-handle:active {
		background: color-mix(in srgb, var(--accent) 40%, transparent);
	}

	.toggle,
	.toggle-space {
		flex-shrink: 0;
		width: 18px;
		height: 18px;
	}

	.toggle {
		display: inline-flex;
		align-items: center;
		justify-content: center;
		padding: 0;
		border: 0;
		border-radius: 3px;
		background: transparent;
		color: var(--text-secondary);
		cursor: pointer;
	}

	.toggle:hover:not(:disabled) {
		background: var(--bg-secondary);
		color: var(--text-primary);
	}

	.toggle:disabled {
		cursor: default;
	}

	.chevron {
		display: inline-block;
		font-size: 1rem;
		line-height: 1;
		transition: transform 0.1s;
	}

	.chevron.open {
		transform: rotate(90deg);
	}

	.rows {
		flex: 1;
		overflow-y: auto;
		/* Always reserve scrollbar gutter so the Run button on each row
		   doesn't slide under the panel's right border the moment the list
		   grows tall enough to scroll. */
		scrollbar-gutter: stable;
	}

	.empty {
		padding: 16px 12px;
		font-size: 0.82rem;
		color: var(--text-secondary);
		font-style: italic;
	}

	.row {
		display: flex;
		align-items: center;
		gap: 4px;
		width: 100%;
		box-sizing: border-box;
		padding: 8px 12px 8px 6px;
		border-bottom: 1px solid var(--border);
		background: transparent;
		color: var(--text-primary);
		cursor: pointer;
	}

	.row:hover {
		background: var(--bg-primary);
	}

	.row.selected {
		background: color-mix(in srgb, var(--accent) 12%, transparent);
	}

	.row-main {
		display: flex;
		flex-direction: column;
		gap: 2px;
		flex: 1;
		min-width: 0;
	}

	.name {
		font-size: 0.9rem;
		font-weight: 500;
		overflow-wrap: anywhere;
	}

	.row.child .name {
		font-size: 0.85rem;
	}

	.rename {
		width: 100%;
		box-sizing: border-box;
		padding: 2px 6px;
		font-size: 0.9rem;
		border: 1px solid var(--accent);
		border-radius: 4px;
		background: var(--bg-input);
		color: var(--text-primary);
		outline: none;
	}

	.badge {
		display: inline-block;
		margin-left: 6px;
		padding: 0 6px;
		border-radius: 999px;
		font-size: 0.62rem;
		font-weight: 600;
		text-transform: uppercase;
		letter-spacing: 0.04em;
		vertical-align: middle;
		background: color-mix(in srgb, var(--accent) 18%, transparent);
		color: var(--accent);
	}

	/* Kept readable: the row still opens to show its past runs. */
	.row.paused .row-main,
	.row.archived .row-main {
		opacity: 0.6;
	}

	.paused-tag {
		margin-left: 6px;
		font-size: 0.7rem;
		font-weight: 500;
		color: var(--text-secondary);
	}

	.meta {
		font-size: 0.75rem;
		color: var(--text-secondary);
	}

	.job-run-btn {
		width: 28px;
		height: 28px;
		border: 1px solid var(--border);
		background: var(--bg-primary);
		color: var(--accent);
		border-radius: 4px;
		font-size: 0.78rem;
		cursor: pointer;
		display: inline-flex;
		align-items: center;
		justify-content: center;
		flex-shrink: 0;
	}

	.job-run-btn:hover:not(:disabled) {
		background: color-mix(in srgb, var(--accent) 15%, transparent);
		border-color: var(--accent);
	}

	.job-run-btn:disabled {
		opacity: 0.4;
		cursor: not-allowed;
	}

	.hide-btn {
		display: none;
		padding: 4px 10px;
		font-size: 0.78rem;
		border: 1px solid var(--border);
		background: none;
		color: var(--text-secondary);
		border-radius: 4px;
		cursor: pointer;
	}

	@media (max-width: 720px) {
		.job-list {
			position: absolute;
			inset: 0 auto 0 0;
			/* Above the job, below Settings. */
			z-index: 15;
			max-width: 85%;
			box-shadow: 4px 0 16px rgba(0, 0, 0, 0.2);
		}

		.job-list:not(.open),
		.resize-handle {
			display: none;
		}

		.hide-btn {
			display: block;
		}
	}
</style>
