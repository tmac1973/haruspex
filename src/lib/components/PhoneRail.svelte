<script lang="ts">
	/**
	 * The strip that stands for a closed list at the edge of a phone's screen,
	 * and opens it. A wide window shows the list itself, and no strip: which of
	 * the two is only CSS, so turning the phone changes it at once.
	 */
	interface Props {
		/** What the strip reads. */
		name: string;
		/** What a click does, as the tooltip and to a screen reader. */
		label: string;
		/** The list's edge of the screen. */
		side?: 'left' | 'right';
		onopen: () => void;
	}

	let { name, label, side = 'left', onopen }: Props = $props();
</script>

<button class="rail {side}" onclick={onopen} title={label} aria-label={label}>
	<span class="glyph">{side === 'left' ? '›' : '‹'}</span>
	<span class="name">{name}</span>
</button>

<style>
	.rail {
		display: none;
		flex-direction: column;
		align-items: center;
		gap: 8px;
		padding: 12px 4px;
		width: 28px;
		flex-shrink: 0;
		border: 0;
		background: var(--bg-secondary);
		color: var(--text-secondary);
		cursor: pointer;
	}

	@media (max-width: 720px) {
		.rail {
			display: flex;
		}
	}

	.rail:hover {
		color: var(--text-primary);
	}

	.left {
		border-right: 1px solid var(--border);
	}

	.right {
		border-left: 1px solid var(--border);
	}

	.glyph {
		font-size: 1.2rem;
		line-height: 1;
	}

	.name {
		writing-mode: vertical-rl;
		transform: rotate(180deg);
		font-size: 0.75rem;
		letter-spacing: 0.05em;
		text-transform: uppercase;
	}
</style>
