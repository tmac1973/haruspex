<script lang="ts">
	/**
	 * The header's sign that a spoken conversation is on in this window: what it
	 * is doing, and with which chat. A click opens the chat, the × turns the
	 * conversation off.
	 */
	import { getConversation, stopConversation } from '#lib/audio/conversation/controller.svelte.ts';

	const conversation = $derived(getConversation());
	const label = $derived(conversation?.target.label() ?? '');
</script>

{#if conversation}
	<div
		class="conversation-badge"
		class:quiet={conversation.held || conversation.paused}
		role="group"
		aria-label="Conversation"
	>
		<button class="open" title="Open “{label}”" onclick={() => conversation.target.show()}>
			<svg
				width="14"
				height="14"
				viewBox="0 0 24 24"
				fill="none"
				stroke="currentColor"
				stroke-width="2"
				stroke-linecap="round"
				aria-hidden="true"
			>
				<path d="M12 1a3 3 0 0 0-3 3v8a3 3 0 0 0 6 0V4a3 3 0 0 0-3-3z"></path>
				<path d="M19 10v2a7 7 0 0 1-14 0v-2"></path>
				<line x1="12" y1="19" x2="12" y2="23"></line>
			</svg>
			<span>{conversation.state}</span>
			<span class="label">{label}</span>
		</button>
		<button
			class="off"
			title="Turn the conversation off"
			aria-label="Turn the conversation off"
			onclick={stopConversation}
		>
			×
		</button>
	</div>
{/if}

<style>
	.conversation-badge {
		display: inline-flex;
		align-items: center;
		flex: none;
		border: 1px solid color-mix(in srgb, var(--accent) 45%, transparent);
		border-radius: 12px;
		color: var(--accent);
		background: color-mix(in srgb, var(--accent) 10%, var(--bg-secondary));
		overflow: hidden;
	}

	.conversation-badge.quiet {
		opacity: 0.7;
	}

	button {
		border: 0;
		background: none;
		color: inherit;
		font-family: inherit;
		font-size: 0.8rem;
		font-weight: 500;
		cursor: pointer;
	}

	button:hover {
		background: color-mix(in srgb, var(--accent) 18%, transparent);
	}

	.open {
		display: inline-flex;
		align-items: center;
		gap: 6px;
		padding: 4px 4px 4px 10px;
		white-space: nowrap;
	}

	/* In a narrow window the chat's name gives way, never the state or the ×. */
	.label {
		max-width: clamp(3rem, 20vw - 5rem, 10rem);
		overflow: hidden;
		text-overflow: ellipsis;
		color: var(--text-secondary);
	}

	.off {
		padding: 4px 9px 4px 6px;
		font-size: 0.95rem;
		line-height: 1;
	}
</style>
