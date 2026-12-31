<script lang="ts" module>
	/** Folded or not, for every session: until the app closes. */
	let folded = $state(false);
</script>

<script lang="ts">
	/**
	 * The agent's to-do list, between the conversation and the message box: the
	 * To-do list helper's (Settings → Code → Helpers). Folded, it is one line
	 * with the step in progress.
	 */
	import Checklist from '#lib/components/Checklist.svelte';
	import { checklistOf, shownTodos } from '#lib/code/todos.ts';
	import type { CodeSessionView } from '#lib/code/sessionView.ts';

	let { session }: { session: CodeSessionView } = $props();

	const todos = $derived(shownTodos(session));
	const done = $derived(todos?.filter((t) => t.status === 'completed').length ?? 0);
	const now = $derived(todos?.find((t) => t.status === 'in_progress')?.content);
</script>

{#if todos}
	<div class="todos" data-testid="code-todos">
		<button
			class="head"
			aria-expanded={!folded}
			title="The agent's steps for this work (Settings → Code → Helpers → To-do list)."
			onclick={() => (folded = !folded)}
		>
			<span class="arrow">{folded ? '▸' : '▾'}</span>
			<span>To-do {done}/{todos.length}</span>
			{#if folded && now}<span class="now">{now}</span>{/if}
		</button>
		{#if !folded}
			<div class="list"><Checklist entries={checklistOf(todos)} /></div>
		{/if}
	</div>
{/if}

<style>
	.todos {
		flex-shrink: 0;
		border-top: 1px solid var(--border);
		padding: 4px 16px;
	}

	.head {
		display: flex;
		align-items: baseline;
		gap: 6px;
		width: 100%;
		padding: 2px 0;
		appearance: none;
		background: none;
		border: 0;
		font: inherit;
		font-size: 0.78rem;
		color: var(--text-secondary);
		text-align: left;
		white-space: nowrap;
		cursor: pointer;
	}

	.head:hover {
		color: var(--text-primary);
	}

	.arrow {
		width: 1em;
		text-align: center;
	}

	.now {
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		color: var(--text-primary);
	}

	.list {
		max-height: min(30vh, 220px);
		overflow-y: auto;
		padding: 2px 0 4px;
	}
</style>
