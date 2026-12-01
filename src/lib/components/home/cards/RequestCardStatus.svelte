<script lang="ts">
	/**
	 * Shared status lines for Home request cards (running, queued, last-run
	 * failure, and row-read error).
	 */
	import { CARD_JOB_WAIT_TIP } from '#lib/home/jobsCard.ts';
	import type { JobRunSummary } from '#lib/stores/jobRuns.svelte.ts';

	interface Props {
		running: boolean;
		waiting: boolean;
		queued: boolean;
		failed: JobRunSummary | null;
		readError: string | null;
	}

	let { running, waiting, queued, failed, readError }: Props = $props();
</script>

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

<style>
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
</style>
