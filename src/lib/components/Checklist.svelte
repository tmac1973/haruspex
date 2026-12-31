<script lang="ts">
	/** Steps with a mark each: to do, running, done or blocked. */
	import type { ChecklistEntry } from '#lib/ipc/gen/ChecklistEntry.ts';

	let { entries }: { entries: ChecklistEntry[] } = $props();

	const MARKS: Record<string, { mark: string; says: string }> = {
		done: { mark: '✓', says: 'Done' },
		blocked: { mark: '✗', says: 'Blocked' },
		running: { mark: '▸', says: 'Running' }
	};
	const markOf = (status: string) => MARKS[status] ?? { mark: '·', says: 'To do' };
</script>

<ul class="checklist">
	{#each entries as entry, i (i)}
		{@const { mark, says } = markOf(entry.status)}
		<li class="check-{entry.status}">
			<span class="check-mark" role="img" aria-label={says}>{mark}</span>
			<span class="check-label">{entry.label}</span>
			{#if entry.detail}<span class="check-detail">{entry.detail}</span>{/if}
		</li>
	{/each}
</ul>

<style>
	.checklist {
		list-style: none;
		margin: 0;
		padding: 0;
		display: flex;
		flex-direction: column;
		gap: 2px;
		font-size: 0.82rem;
	}

	.checklist li {
		display: flex;
		align-items: baseline;
		gap: 6px;
		color: var(--text-secondary);
	}

	.check-mark {
		width: 1em;
		text-align: center;
		flex-shrink: 0;
	}

	.check-label {
		min-width: 0;
		overflow-wrap: anywhere;
	}

	.check-done .check-mark {
		color: var(--success);
	}

	.checklist .check-blocked {
		color: var(--error-text);
	}

	.check-running .check-label {
		color: var(--text-primary);
		font-weight: 600;
	}

	.check-detail {
		font-size: 0.74rem;
		opacity: 0.8;
	}
</style>
