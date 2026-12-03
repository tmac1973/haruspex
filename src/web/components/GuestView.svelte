<script lang="ts">
	interface GuestMessage {
		role: 'user' | 'assistant';
		content: string;
	}

	interface Props {
		conversationId: string;
		messages: GuestMessage[];
		busy?: boolean;
		onSend: (text: string) => void;
		onCancel?: () => void;
	}

	let { conversationId, messages, busy = false, onSend, onCancel }: Props = $props();
	let draft = $state('');

	function submit(e: Event) {
		e.preventDefault();
		const text = draft.trim();
		if (!text || busy) return;
		draft = '';
		onSend(text);
	}
</script>

<section class="guest-view" data-conversation-id={conversationId}>
	<header class="guest-header">
		<span class="guest-badge">Guest Session</span>
	</header>

	<div class="guest-messages">
		{#each messages as msg, i (i)}
			<article class="guest-msg {msg.role}">
				<div class="guest-role">{msg.role === 'user' ? 'You' : 'Haruspex'}</div>
				<div class="guest-body">{msg.content}</div>
			</article>
		{/each}
	</div>

	<form class="guest-composer" onsubmit={submit}>
		<input
			type="text"
			bind:value={draft}
			placeholder="Message Haruspex..."
			disabled={busy}
			aria-label="Message"
		/>
		{#if busy && onCancel}
			<button type="button" onclick={onCancel}>Stop</button>
		{:else}
			<button type="submit" disabled={busy || !draft.trim()}>Send</button>
		{/if}
	</form>
</section>

<style>
	.guest-view {
		display: flex;
		flex-direction: column;
		height: 100%;
		gap: 0.75rem;
		padding: 1rem;
	}
	.guest-header {
		display: flex;
		align-items: center;
		justify-content: space-between;
	}
	.guest-badge {
		font-size: 0.75rem;
		font-weight: 600;
		opacity: 0.75;
	}
	.guest-messages {
		flex: 1;
		overflow-y: auto;
		display: flex;
		flex-direction: column;
		gap: 0.75rem;
	}
	.guest-msg {
		padding: 0.6rem 0.8rem;
		border-radius: 0.5rem;
		background: rgba(255, 255, 255, 0.04);
	}
	.guest-role {
		font-size: 0.7rem;
		opacity: 0.6;
		margin-bottom: 0.2rem;
	}
	.guest-composer {
		display: flex;
		gap: 0.5rem;
	}
	.guest-composer input {
		flex: 1;
		padding: 0.5rem 0.75rem;
		border-radius: 0.4rem;
	}
</style>
