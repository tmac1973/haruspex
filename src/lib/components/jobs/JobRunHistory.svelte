<script lang="ts">
	import {
		deleteAllJobRuns,
		deleteJobRun,
		getRunsForJob,
		loadRunsForJob,
		type JobRunSummary
	} from '#lib/stores/jobRuns.svelte.ts';
	import { formatDuration, formatShortWhen } from '#lib/utils/format.ts';
	import { activatable } from '#lib/actions/activatable.ts';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import PhoneRail from '#lib/components/PhoneRail.svelte';
	import {
		getActiveRunForJob,
		isRunRunning,
		removeQueuedRun,
		removeQueuedRunsForJob
	} from '#lib/agent/jobs/runner.svelte.ts';

	interface Props {
		jobId: number;
		selectedRunId: number | null;
		onselect: (runId: number) => void;
		onrundeleted?: (runId: number) => void;
		onallrunsdeleted?: () => void;
	}

	const { jobId, selectedRunId, onselect, onrundeleted, onallrunsdeleted }: Props = $props();

	/** Open over the job, on a phone; a wide window always shows it. */
	let open = $state(false);

	const runs = $derived(getRunsForJob(jobId));
	// The run in progress can't be deleted from under the runner — it is
	// cancelled first — and so this job's history can't be cleared while it runs.
	const jobRunning = $derived(getActiveRunForJob(jobId)?.status === 'running');

	$effect(() => {
		void loadRunsForJob(jobId);
	});

	function durationLabel(run: JobRunSummary): string {
		if (run.started_at && run.finished_at) {
			return formatDuration(run.finished_at - run.started_at);
		}
		if (run.status === 'running') return 'in progress';
		return '';
	}

	// Pending destructive action awaiting ConfirmDialog: one run or the
	// whole history (count captured at request time for the dialog copy).
	type PendingDelete = { kind: 'run'; run: JobRunSummary } | { kind: 'all'; count: number };
	let pendingDelete = $state<PendingDelete | null>(null);

	const deleteDialog = $derived.by(() => {
		if (!pendingDelete) return null;
		if (pendingDelete.kind === 'run') {
			if (pendingDelete.run.status === 'queued') {
				return {
					title: 'Remove queued run?',
					message: 'It will not start, and it is removed from this list.'
				};
			}
			const label = `${formatShortWhen(pendingDelete.run.queued_at)} (${pendingDelete.run.status})`;
			return {
				title: 'Delete run?',
				message: `Delete run from ${label}? This cannot be undone.`
			};
		}
		const n = pendingDelete.count;
		return {
			title: 'Delete all runs?',
			message: `Delete all ${n} run${n === 1 ? '' : 's'} for this job? This cannot be undone.`
		};
	});

	function requestDeleteRun(run: JobRunSummary, e: MouseEvent) {
		e.stopPropagation();
		pendingDelete = { kind: 'run', run };
	}

	function requestClearAll() {
		if (runs.length === 0) return;
		pendingDelete = { kind: 'all', count: runs.length };
	}

	async function confirmPendingDelete() {
		const pending = pendingDelete;
		pendingDelete = null;
		if (!pending) return;
		if (pending.kind === 'run') {
			if (isRunRunning(pending.run.id)) return;
			// Out of the queue first, so it can't start in between.
			removeQueuedRun(pending.run.id);
			const ok = await deleteJobRun(jobId, pending.run.id);
			if (ok) onrundeleted?.(pending.run.id);
		} else {
			if (jobRunning) return;
			removeQueuedRunsForJob(jobId);
			const ok = await deleteAllJobRuns(jobId);
			if (ok) onallrunsdeleted?.();
		}
	}
</script>

<PhoneRail name="History" label="Show history" side="right" onopen={() => (open = true)} />
<div class="history" class:open>
	<div class="header">
		<span class="title">History</span>
		{#if runs.length > 0}
			<button
				type="button"
				class="clear-all"
				onclick={requestClearAll}
				disabled={jobRunning}
				title={jobRunning
					? 'This job is running — cancel it first'
					: 'Delete every run in this list. Cannot be undone.'}
			>
				Clear all
			</button>
		{/if}
		<button
			type="button"
			class="hide-btn"
			title="Hide history"
			aria-label="Hide history"
			onclick={() => (open = false)}
		>
			›
		</button>
	</div>
	<div class="rows thin-scroll">
		{#if runs.length === 0}
			<div class="empty">No runs yet.</div>
		{:else}
			{#each runs as run (run.id)}
				<div
					class="row"
					class:selected={selectedRunId === run.id}
					use:activatable={() => {
						onselect(run.id);
						open = false;
					}}
				>
					<div class="row-content">
						<div class="row-top">
							<span class="when">{formatShortWhen(run.queued_at)}</span>
							<span
								class="status-dot status-{run.status}"
								title={run.status}
								aria-label={run.status}
							></span>
						</div>
						<div class="row-bottom">
							<span class="trigger">{run.trigger}</span>
							<span class="duration">{durationLabel(run)}</span>
						</div>
					</div>
					<button
						type="button"
						class="delete-btn"
						data-no-activate
						aria-label={run.status === 'queued' ? 'Remove from queue' : 'Delete run'}
						title={isRunRunning(run.id)
							? 'This run is in progress — cancel it first'
							: run.status === 'queued'
								? 'Remove from the queue'
								: 'Delete this run'}
						disabled={isRunRunning(run.id)}
						onclick={(e) => requestDeleteRun(run, e)}
					>
						×
					</button>
				</div>
			{/each}
		{/if}
	</div>
</div>

{#if deleteDialog}
	<ConfirmDialog
		open
		title={deleteDialog.title}
		message={deleteDialog.message}
		confirmLabel="Delete"
		onconfirm={confirmPendingDelete}
		oncancel={() => (pendingDelete = null)}
	/>
{/if}

<style>
	.history {
		width: 250px;
		min-width: 250px;
		border-left: 1px solid var(--border);
		display: flex;
		flex-direction: column;
		background: var(--bg-secondary);
	}

	.header {
		padding: 10px 12px;
		border-bottom: 1px solid var(--border);
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 8px;
	}

	.title {
		font-size: 0.78rem;
		text-transform: uppercase;
		letter-spacing: 0.06em;
		color: var(--text-secondary);
		font-weight: 600;
	}

	.clear-all {
		background: none;
		border: none;
		padding: 0;
		color: var(--text-secondary);
		font-size: 0.72rem;
		text-transform: uppercase;
		letter-spacing: 0.04em;
		cursor: pointer;
	}

	.clear-all:hover {
		color: var(--error-text);
	}

	.rows {
		flex: 1;
		overflow-y: auto;
		overflow-x: hidden;
		scrollbar-gutter: stable;
	}

	.empty {
		padding: 16px 12px;
		font-size: 0.82rem;
		color: var(--text-secondary);
		font-style: italic;
	}

	.row {
		box-sizing: border-box;
		display: flex;
		flex-direction: row;
		align-items: center;
		gap: 8px;
		width: 100%;
		text-align: left;
		padding: 8px 12px;
		border: none;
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

	.row-content {
		flex: 1;
		min-width: 0;
		display: flex;
		flex-direction: column;
		gap: 4px;
	}

	.row-top,
	.row-bottom {
		display: flex;
		justify-content: space-between;
		align-items: center;
		gap: 6px;
		min-width: 0;
	}

	.when {
		font-size: 0.82rem;
		font-weight: 500;
	}

	.status-dot {
		width: 9px;
		height: 9px;
		border-radius: 50%;
		background: var(--text-secondary);
		flex-shrink: 0;
		border: 1px solid var(--border);
	}

	.status-dot.status-running {
		background: var(--accent);
		border-color: var(--accent);
	}

	.status-dot.status-succeeded {
		background: var(--success);
		border-color: var(--success);
	}

	.status-dot.status-failed,
	.status-dot.status-cancelled,
	.status-dot.status-interrupted {
		background: var(--error-text);
		border-color: var(--error-border);
	}

	.trigger,
	.duration {
		font-size: 0.72rem;
		color: var(--text-secondary);
	}

	.duration {
		font-variant-numeric: tabular-nums;
	}

	.delete-btn {
		flex: 0 0 auto;
		width: 22px;
		height: 22px;
		display: inline-flex;
		align-items: center;
		justify-content: center;
		border: none;
		padding: 0;
		border-radius: 4px;
		font-size: 1.1rem;
		line-height: 1;
		color: var(--text-secondary);
		background: transparent;
		cursor: pointer;
	}

	.delete-btn:hover,
	.delete-btn:focus-visible {
		color: var(--error-text);
		background: var(--error-bg);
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
		.history {
			position: absolute;
			inset: 0 0 0 auto;
			/* Above the job, below Settings. */
			z-index: 15;
			box-shadow: -4px 0 16px rgba(0, 0, 0, 0.2);
		}

		.history:not(.open) {
			display: none;
		}

		.hide-btn {
			display: block;
		}
	}
</style>
