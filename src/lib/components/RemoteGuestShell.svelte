<script lang="ts">
	import { onMount } from 'svelte';
	import type { ConversationWithMessages } from '#lib/ipc/gen/ConversationWithMessages.ts';
	import {
		blankCoreTurnState,
		CoreChatDriver,
		type CoreTurnState
	} from '#lib/stores/chat/coreDriver.ts';
	import { startCoreEventBridge } from '#lib/stores/coreEventBridge.svelte.ts';
	import { logoutRemoteSession } from '#lib/stores/sessionRole.svelte.ts';

	interface Props {
		conversationId: string;
	}

	let { conversationId }: Props = $props();
	let conversation = $state<ConversationWithMessages | null>(null);
	let turn = $state<CoreTurnState>(blankCoreTurnState());
	let draft = $state('');

	const driver = new CoreChatDriver({
		onStateChange: (id, state) => {
			if (id === conversationId) turn = state;
		},
		onReloadConversation: (id, data) => {
			if (id === conversationId) conversation = data;
		}
	});

	onMount(() => {
		driver.start();
		void startCoreEventBridge();
		void driver.reload(conversationId);
		return () => driver.stop();
	});

	async function send(): Promise<void> {
		const text = draft.trim();
		if (!text || turn.busy) return;
		draft = '';
		await driver.sendChatTurn({ conversationId, content: text });
	}
</script>

<main class="guest-shell">
	<header class="guest-header">
		<h1>{conversation?.title ?? 'Shared Chat'}</h1>
		<button class="sign-out" type="button" onclick={() => void logoutRemoteSession()}>
			Sign out
		</button>
	</header>

	<section class="guest-messages">
		{#each conversation?.messages ?? [] as msg (msg.id)}
			<article class="msg msg-{msg.role}">
				<div class="role">{msg.role}</div>
				<div class="body">{msg.content}</div>
			</article>
		{/each}
		{#if turn.busy}
			<article class="msg msg-assistant streaming">
				<div class="role">assistant</div>
				<div class="body">{turn.streamingText || turn.activeStepLabel || 'Thinking…'}</div>
			</article>
		{/if}
		{#if turn.error}
			<p class="error" role="alert">{turn.error}</p>
		{/if}
	</section>

	<form
		class="guest-composer"
		onsubmit={(e) => {
			e.preventDefault();
			void send();
		}}
	>
		<input type="text" bind:value={draft} placeholder="Message…" disabled={turn.busy} />
		{#if turn.busy}
			<button type="button" onclick={() => void driver.cancelChatTurn(conversationId)}>Stop</button>
		{:else}
			<button type="submit" disabled={!draft.trim()}>Send</button>
		{/if}
	</form>
</main>

<style>
	.guest-shell {
		display: flex;
		flex-direction: column;
		height: 100dvh;
		max-width: 52rem;
		margin: 0 auto;
		background: var(--bg-primary, #111318);
		color: var(--text-primary, #eef1f6);
	}
	.guest-header {
		display: flex;
		align-items: center;
		justify-content: space-between;
		padding: 0.75rem 1rem;
		border-bottom: 1px solid var(--border-color, #2c313c);
	}
	.guest-header h1 {
		margin: 0;
		font-size: 1rem;
	}
	.sign-out {
		background: transparent;
		border: 1px solid var(--border-color, #2c313c);
		color: inherit;
		padding: 0.35rem 0.7rem;
		border-radius: 6px;
		cursor: pointer;
	}
	.guest-messages {
		flex: 1;
		overflow-y: auto;
		padding: 1rem;
		display: flex;
		flex-direction: column;
		gap: 0.75rem;
	}
	.msg {
		padding: 0.75rem 1rem;
		border-radius: 10px;
		background: var(--bg-secondary, #1a1d24);
	}
	.msg-user {
		align-self: flex-end;
		background: var(--accent-muted, #1e3a5f);
	}
	.role {
		font-size: 0.72rem;
		text-transform: uppercase;
		opacity: 0.65;
		margin-bottom: 0.25rem;
	}
	.body {
		white-space: pre-wrap;
		word-break: break-word;
	}
	.error {
		color: #f87171;
	}
	.guest-composer {
		display: flex;
		gap: 0.5rem;
		padding: 0.75rem 1rem;
		border-top: 1px solid var(--border-color, #2c313c);
	}
	.guest-composer input {
		flex: 1;
		padding: 0.6rem 0.85rem;
		border-radius: 8px;
		border: 1px solid var(--border-color, #2c313c);
		background: var(--bg-secondary, #1a1d24);
		color: inherit;
	}
	.guest-composer button {
		padding: 0.6rem 1.1rem;
		border-radius: 8px;
		border: none;
		background: var(--accent, #4f86f7);
		color: #fff;
		font-weight: 600;
		cursor: pointer;
	}
</style>
