<script lang="ts">
	/**
	 * Home's GitHub requests card: the /haruspex comments its job has seen,
	 * newest first, with each one's state. Strangers' and other ignored ones
	 * are listed too. A row opens its pull request, its findings or the
	 * trigger comment on GitHub; ⋯ has the run and, for a failed fix, its
	 * worktree.
	 */
	import type { HomeCard } from '#lib/ipc/gen/HomeCard.ts';
	import { cardRunState } from '#lib/home/cardRun.ts';
	import { CARD_JOB_WAIT_TIP } from '#lib/home/jobsCard.ts';
	import { lastActive } from '#lib/code/sessionList.ts';
	import { serverNotice } from '#lib/home/github.ts';
	import { getJob, getJobs } from '#lib/stores/jobs.svelte.ts';
	import { setActiveTab } from '#lib/stores/activeTab.svelte.ts';
	import { selectJob } from '#lib/stores/jobsTabSelection.svelte.ts';
	import { openCodeSessionAt } from '#lib/stores/code.svelte.ts';
	import { listGitHubRequests } from '#lib/stores/githubRequests.ts';
	import { openInBrowser } from '#lib/utils/openInBrowser.ts';
	import ItemActions, { type ItemAction } from '#lib/components/home/ItemActions.svelte';
	import {
		listedRepos,
		parseGitHubRequestsConfig
	} from '#lib/agent/jobs/types/github-requests/config.ts';
	import {
		homeGitHubRequest,
		rowLink,
		triggerHint,
		type HomeGitHubRequest
	} from '#lib/home/githubRequests.ts';
	import { errMessage } from '#lib/utils/error.ts';

	/** Rows the card lists. */
	const LIMIT = 20;

	let { card }: { card: HomeCard } = $props();

	const jobId = $derived(card.job_id);
	const { latestRun, running, waiting, queued, failed } = $derived(cardRunState(jobId));
	const blocked = $derived(serverNotice());

	/** The repos the job watches, read again whenever the job is saved. */
	let repos = $state<string[] | null>(null);
	const jobSaved = $derived(getJobs().find((j) => j.id === jobId)?.updated_at);
	$effect(() => {
		const id = jobId;
		void jobSaved;
		if (id === null) return;
		let live = true;
		void getJob(id)
			.then((job) => {
				if (live && job) {
					repos = listedRepos(parseGitHubRequestsConfig(job.type_config)).map((r) => r.repo);
				}
			})
			.catch((e: unknown) => console.warn('GitHub requests: reading the job failed', e));
		return () => {
			live = false;
		};
	});

	/** The rows, read when the card mounts and after each run of its job. */
	let rows = $state<HomeGitHubRequest[] | null>(null);
	let readError = $state<string | null>(null);
	const runKey = $derived(`${latestRun?.latest?.id ?? ''}:${latestRun?.latest?.status ?? ''}`);
	$effect(() => {
		const id = jobId;
		void runKey;
		if (id === null) return;
		let live = true;
		void listGitHubRequests(id, LIMIT)
			.then((r) => {
				if (!live) return;
				rows = r.map(homeGitHubRequest);
				readError = null;
			})
			.catch((e: unknown) => {
				if (live) readError = errMessage(e);
			});
		return () => {
			live = false;
		};
	});

	function openRun(id: number, runId: number | null) {
		selectJob(id, runId);
		setActiveTab('jobs');
	}

	function actions(row: HomeGitHubRequest): ItemAction[] {
		const list: ItemAction[] = [
			{ label: 'Open trigger comment', run: () => void openInBrowser(row.commentUrl) }
		];
		if (jobId !== null && row.runId !== null) {
			const id = jobId;
			list.push({ label: 'Open run', run: () => openRun(id, row.runId) });
		}
		if (row.chainedJobId !== null) {
			const id = row.chainedJobId;
			list.push({ label: 'Open fix run', run: () => openRun(id, null) });
		}
		if (row.state === 'Failed' && row.worktree) {
			const path = row.worktree;
			list.push({ label: 'Open worktree in Code', run: () => void openCodeSessionAt(path) });
		}
		return list;
	}
</script>

{#if jobId === null}
	<p class="muted">This card's job was deleted. Remove the card and add it again.</p>
{:else}
	<div class="body" class:off={blocked !== null} title={blocked ?? undefined}>
		{#if blocked}
			<p class="muted">{blocked}</p>
		{/if}
		{#if repos}
			<p class="setup">{triggerHint(repos)}</p>
		{/if}
		{#if running}
			<p class="muted" title={waiting ? CARD_JOB_WAIT_TIP : undefined}>
				{waiting ? 'Waiting for model…' : 'Checking for requests…'}
			</p>
		{:else if queued}
			<p class="muted">Queued</p>
		{/if}
		{#if failed}
			<p class="error" title={failed.error ?? undefined}>
				The last check failed{failed.error ? `: ${failed.error}` : '.'}
			</p>
		{/if}
		{#if readError}
			<p class="error" title={readError}>Couldn't read the requests: {readError}</p>
		{/if}
		{#if rows && rows.length > 0}
			<ul>
				{#each rows as row (row.id)}
					{@const link = rowLink(row)}
					<li>
						<button class="row" title={link} onclick={() => void openInBrowser(link)}>
							<span class="subject">{row.repo}#{row.issue} · {row.verb}</span>
						</button>
						<div class="meta">
							<span class="chip" data-state={row.state}>{row.state}</span>
							{#if row.reason}<span class="reason">{row.reason}</span>{/if}
							<span class="when">{lastActive(row.at)}</span>
							<ItemActions label="{row.repo}#{row.issue}" actions={actions(row)} />
						</div>
					</li>
				{/each}
			</ul>
		{:else if rows}
			<p class="muted">No requests yet.</p>
		{/if}
	</div>
{/if}

<style>
	.body.off {
		opacity: 0.55;
	}

	.setup {
		margin: 0 0 8px;
		font-size: 0.85rem;
		color: var(--text-secondary);
		overflow-wrap: anywhere;
	}

	.muted {
		color: var(--text-secondary);
		font-size: 0.85rem;
	}

	.error {
		color: var(--error-text);
		font-size: 0.85rem;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	ul {
		list-style: none;
		margin: 0;
		padding: 0;
		display: flex;
		flex-direction: column;
		gap: 4px;
	}

	li {
		padding: 4px 8px;
		border-radius: 6px;
	}

	li:hover {
		background: var(--bg-hover);
	}

	.row {
		display: block;
		width: 100%;
		text-align: left;
		padding: 0;
		border: none;
		background: none;
		color: inherit;
		font: inherit;
		cursor: pointer;
	}

	.subject {
		display: block;
		font-size: 0.9rem;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.meta {
		display: flex;
		align-items: center;
		gap: 6px;
		font-size: 0.78rem;
		color: var(--text-secondary);
	}

	.when {
		margin-right: auto;
	}

	.chip {
		padding: 0 6px;
		border-radius: 8px;
		border: 1px solid var(--border);
	}

	.chip[data-state='Posted'],
	.chip[data-state='PR opened'] {
		color: var(--success-text, inherit);
	}

	.chip[data-state='Failed'],
	.chip[data-state='Ignored'] {
		color: var(--error-text);
	}
</style>
