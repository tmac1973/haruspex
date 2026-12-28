<script lang="ts">
	/**
	 * Inline mid-turn checkpoint bar shown when an interactive turn pauses at a
	 * step limit or stuckness threshold. Lets the user continue, lift the cap
	 * for the turn, wrap up cleanly, or type steering in the composer below.
	 */
	import type { CheckpointEvent } from '#lib/agent/turnTypes.ts';

	interface Props {
		event: CheckpointEvent;
		onContinue: () => void;
		onUnlimited?: () => void;
		onWrapUp: () => void;
	}

	let { event, onContinue, onUnlimited, onWrapUp }: Props = $props();

	const message = $derived(
		event.kind === 'step_limit'
			? `Paused at ${event.stepsTaken} steps — still working. Send a message below to steer, or choose how to proceed.`
			: `Paused — ${event.detail}. Send a message below to guide the agent, or choose how to proceed.`
	);

	const continueLabel = $derived(
		event.kind === 'step_limit' ? `Continue (+${event.stepIncrement})` : 'Continue'
	);
</script>

<div class="checkpoint-bar" role="status" data-testid="checkpoint-bar">
	<span class="checkpoint-text">⏸ {message}</span>
	<div class="checkpoint-actions">
		<button class="primary-btn" onclick={onContinue}>{continueLabel}</button>
		{#if event.kind === 'step_limit' && onUnlimited}
			<button class="secondary-btn" onclick={onUnlimited}>Keep going (no limit)</button>
		{/if}
		<button class="secondary-btn" onclick={onWrapUp}>Wrap up now</button>
	</div>
</div>

<style>
	.checkpoint-bar {
		/* The turn waits for this answer, so it shows wherever the reader has scrolled to. */
		position: sticky;
		bottom: 8px;
		z-index: 5;
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 10px;
		margin: 8px 16px 10px;
		padding: 10px 12px;
		border: 1px solid var(--border);
		border-left: 3px solid var(--accent);
		border-radius: 6px;
		background: var(--bg-secondary);
		box-shadow: 0 2px 8px rgba(0, 0, 0, 0.1);
		font-size: 0.84rem;
		color: var(--text-secondary);
	}
	.checkpoint-text {
		flex: 1 1 240px;
		line-height: 1.4;
	}
	.checkpoint-actions {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 6px;
	}
	.primary-btn,
	.secondary-btn {
		flex-shrink: 0;
		padding: 4px 12px;
		border-radius: 6px;
		font-size: 0.8rem;
		cursor: pointer;
	}
	.primary-btn {
		border: 1px solid var(--accent);
		background: var(--accent);
		color: var(--accent-contrast);
	}
	.secondary-btn {
		border: 1px solid var(--border-strong);
		background: var(--bg-primary);
		color: var(--text-primary);
	}
	.primary-btn:hover,
	.secondary-btn:hover {
		opacity: 0.9;
	}
</style>
