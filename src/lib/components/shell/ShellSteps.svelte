<script lang="ts">
	/**
	 * A Shell turn's steps, with what the assistant wrote between them
	 * (`lead`) above the step it came before.
	 */
	import SearchStepComponent from '#lib/components/SearchStep.svelte';
	import { resolvedImages } from '#lib/images/figure.ts';
	import { renderMarkdown } from '#lib/markdown.ts';
	import type { SearchStep } from '#lib/agent/turnTypes.ts';

	const { steps }: { steps: SearchStep[] } = $props();

	/** The steps, split where the assistant wrote something. */
	const blocks = $derived.by(() => {
		const out: { lead?: string; steps: SearchStep[] }[] = [];
		for (const step of steps) {
			if (step.lead || out.length === 0) out.push({ lead: step.lead, steps: [step] });
			else out[out.length - 1].steps.push(step);
		}
		return out;
	});
</script>

<div class="shell-steps">
	{#each blocks as block, i (i)}
		{#if block.lead}
			<div class="lead markdown" data-testid="step-lead">
				{@html renderMarkdown(block.lead, resolvedImages)}
			</div>
		{/if}
		<SearchStepComponent steps={block.steps} />
	{/each}
</div>

<style>
	.shell-steps {
		border-bottom: 1px solid var(--border);
	}

	/* The step list draws a rule under itself; here one goes under them all. */
	.shell-steps :global(.search-steps) {
		border-bottom: 0;
	}

	.lead {
		padding: 8px 16px 0;
		line-height: 1.6;
		overflow-wrap: break-word;
	}
</style>
