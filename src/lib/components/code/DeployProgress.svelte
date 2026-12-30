<script lang="ts">
	/** How far making a project's App Toolchest app is, step by step. */
	import type { DeployStep } from '#lib/ipc/gen/DeployStep.ts';
	import type { DeployRun } from '#lib/stores/deploy.svelte.ts';

	let { run }: { run: Readonly<DeployRun> } = $props();

	/** The app is there already. */
	const opens = $derived(!!run.order.open);
	const MAKE: { step: DeployStep; label: string }[] = [
		{ step: 'create', label: 'Ask App Toolchest for the app' },
		{ step: 'wait', label: 'Set the app up' }
	];
	const STEPS: { step: DeployStep; label: string }[] = $derived([
		...(opens ? [] : MAKE),
		{ step: 'connect', label: 'Get git access' },
		{
			step: 'repository',
			label: opens
				? "Clone the app's code"
				: run.order.name
					? 'Clone the starter project'
					: 'Add the app to the project'
		},
		{ step: 'save', label: 'Connect the project to the app' }
	]);
	const at = $derived(STEPS.findIndex((s) => s.step === run.step));
</script>

<ol aria-label="{opens ? 'Opening' : 'Creating'} {run.order.app}">
	{#each STEPS as { step, label }, i (step)}
		<li
			class:done={i < at}
			class:now={i === at}
			aria-current={i === at ? 'step' : undefined}
			data-testid="deploy-step-{step}"
		>
			<span class="mark" aria-hidden="true">{i < at ? '✓' : i === at ? '●' : '○'}</span>
			{label}
			{#if i === at && run.state === 'stopping'}
				<span class="detail">stopping…</span>
			{:else if i === at && run.detail}
				<span class="detail">{run.detail.replaceAll('_', ' ')}…</span>
			{/if}
		</li>
	{/each}
</ol>

<style>
	ol {
		list-style: none;
		margin: 4px 0 0;
		padding: 0;
		display: flex;
		flex-direction: column;
		gap: 6px;
		font-size: 0.85rem;
		color: var(--text-secondary);
	}

	.now {
		color: var(--text-primary);
	}

	.mark {
		display: inline-block;
		width: 1.2em;
	}

	.done .mark,
	.now .mark {
		color: var(--accent);
	}

	.detail {
		font-size: 0.78rem;
		color: var(--text-secondary);
	}
</style>
