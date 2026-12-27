<script lang="ts">
	import {
		getActiveTab,
		setActiveTab,
		visibleTabs,
		type ActiveTab
	} from '#lib/stores/activeTab.svelte.ts';
	import { getOpenSessions } from '#lib/stores/code.svelte.ts';
	import { isAnyChatBusy } from '#lib/stores/chat.svelte.ts';
	import { anyShellTurnRunning } from '#lib/stores/shell.svelte.ts';
	import { anyNotebookChatBusy } from '#lib/notebooks/notebookChat.svelte.ts';
	import { anyDraftInFlight } from '#lib/home/draftsInFlight.svelte.ts';
	import { getActiveRuns, getQueueDepth } from '#lib/agent/jobs/runner.svelte.ts';
	import TasksChip from '#lib/components/tasks/TasksChip.svelte';

	interface Tab {
		id: ActiveTab;
		label: string;
	}

	const allTabs: Tab[] = [
		{ id: 'home', label: 'Home' },
		{ id: 'chat', label: 'Chat' },
		{ id: 'notebooks', label: 'Notebooks' },
		{ id: 'jobs', label: 'Jobs' },
		{ id: 'shell', label: 'Shell' },
		{ id: 'code', label: 'Code' }
	];

	// Lean mode shows Chat and Jobs alone.
	const tabs = $derived(allTabs.filter((t) => visibleTabs().includes(t.id)));

	// A dot on Chat while any conversation's turn runs or waits.
	const chatBusy = $derived(isAnyChatBusy());

	// A dot on Code while any session's turn runs or waits.
	const codeBusy = $derived(getOpenSessions().some((s) => s.status !== 'idle'));

	// A dot on Shell while any Shell assistant turn runs or waits.
	const shellBusy = $derived(anyShellTurnRunning());

	// A dot on Notebooks while any notebook's chat answers.
	const notebooksBusy = $derived(anyNotebookChatBusy());

	// A dot on Home while a Draft reply is being written.
	const homeBusy = $derived(anyDraftInFlight());

	const active = $derived(getActiveTab());

	// A badge on Jobs while runs go, wait for you (needs input) or queue, so
	// users in the Chat tab still see queue depth at a glance.
	const jobsBadge = $derived.by(() => {
		const running = getActiveRuns().length;
		const queued = getQueueDepth();
		if (running === 0 && queued === 0) return null;
		if (running + queued > 1) return `${running + queued}`;
		if (running) return '●';
		return `${queued}`;
	});
</script>

<div class="tab-bar" role="tablist" aria-label="Main view">
	{#each tabs as tab (tab.id)}
		<button
			role="tab"
			class="tab"
			class:active={active === tab.id}
			aria-selected={active === tab.id}
			tabindex={active === tab.id ? 0 : -1}
			onclick={() => setActiveTab(tab.id)}
		>
			{tab.label}
			{#if tab.id === 'home' && homeBusy}
				<span class="badge" title="A reply is being drafted">●</span>
			{/if}
			{#if tab.id === 'chat' && chatBusy}
				<span class="badge" title="A chat is working">●</span>
			{/if}
			{#if tab.id === 'notebooks' && notebooksBusy}
				<span class="badge" title="A notebook chat is working">●</span>
			{/if}
			{#if tab.id === 'jobs' && jobsBadge !== null}
				<span class="badge" title="Jobs running or queued">{jobsBadge}</span>
			{/if}
			{#if tab.id === 'code' && codeBusy}
				<span class="badge" title="A Code session is working">●</span>
			{/if}
			{#if tab.id === 'shell' && shellBusy}
				<span class="badge" title="A Shell turn is working">●</span>
			{/if}
		</button>
	{/each}
	<TasksChip />
</div>

<style>
	.tab-bar {
		display: flex;
		align-items: stretch;
		gap: 0;
		border-bottom: 1px solid var(--border);
		background: var(--bg-primary);
		flex-shrink: 0;
	}

	.tab {
		appearance: none;
		background: none;
		border: none;
		padding: 9px 18px;
		font-size: 0.85rem;
		font-weight: 500;
		color: var(--text-secondary);
		cursor: pointer;
		border-bottom: 2px solid transparent;
		margin-bottom: -1px;
		transition:
			color 0.12s,
			border-color 0.12s;
	}

	.tab:hover {
		color: var(--text-primary);
	}

	.tab.active {
		color: var(--text-primary);
		border-bottom-color: var(--accent);
	}

	.badge {
		display: inline-flex;
		align-items: center;
		justify-content: center;
		min-width: 18px;
		height: 18px;
		padding: 0 5px;
		margin-left: 6px;
		border-radius: 999px;
		background: var(--accent);
		color: var(--accent-contrast);
		font-size: 0.66rem;
		font-weight: 700;
		line-height: 1;
		vertical-align: middle;
	}

	/* A phone on Remote control: every tab fits, or the bar scrolls sideways. */
	@media (max-width: 720px) {
		.tab-bar {
			overflow-x: auto;
			overflow-y: hidden;
			scrollbar-width: none;
		}

		.tab {
			flex: none;
			padding: 9px 11px;
			margin-bottom: 0;
		}
	}
</style>
