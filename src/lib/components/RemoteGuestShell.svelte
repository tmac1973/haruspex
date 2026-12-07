<script lang="ts">
	/**
	 * A guest's chat in a browser: one conversation on the computer Haruspex
	 * runs on, with web tools only. The layout makes a new one for each chat
	 * (`{#key}`), so New chat starts fresh here, with its own event stream:
	 * core shows a guest the events of its own chat only, decided when the
	 * stream opens.
	 */
	import { onMount, tick } from 'svelte';
	import type { ConversationWithMessages } from '#lib/ipc/gen/ConversationWithMessages.ts';
	import {
		blankCoreTurnState,
		CoreChatDriver,
		type CoreTurnState
	} from '#lib/stores/chat/coreDriver.ts';
	import { startCoreEventBridge, stopCoreEventBridge } from '#lib/stores/coreEventBridge.svelte.ts';
	import {
		logoutRemoteSession,
		setGuestName,
		startGuestNewChat
	} from '#lib/stores/sessionRole.svelte.ts';
	import { deserializeMessageContent } from '#lib/stores/db.ts';
	import { messageText } from '#lib/api.ts';
	import { renderMarkdown, stripMarkdownForTTS } from '#lib/markdown.ts';
	import { errMessage } from '#lib/utils/error.ts';

	interface Props {
		conversationId: string;
		/** A guest-chat guest, with a name and New chat; not a one-chat token. */
		guestChat?: boolean;
		name?: string | null;
	}

	let { conversationId, guestChat = false, name = null }: Props = $props();
	let conversation = $state<ConversationWithMessages | null>(null);
	let turn = $state<CoreTurnState>(blankCoreTurnState());
	let draft = $state('');
	let notice = $state<string | null>(null);
	let list: HTMLElement | undefined = $state();

	/** The name this browser gave, kept so a restart of the app doesn't ask again. */
	const NAME_KEY = 'haruspex.guestName';
	function storedName(): string | null {
		try {
			return localStorage.getItem(NAME_KEY);
		} catch {
			return null;
		}
	}
	function storeName(value: string): void {
		try {
			localStorage.setItem(NAME_KEY, value);
		} catch {
			// Asked again next time.
		}
	}
	let asking = $state(false);
	let nameDraft = $state('');

	/** What the chat shows: what each side said, not the tool calls between. */
	const shown = $derived(
		(conversation?.messages ?? [])
			.filter((m) => m.role === 'user' || m.role === 'assistant')
			.map((m) => ({
				id: m.id,
				role: m.role,
				text: messageText(deserializeMessageContent(m.content)).trim()
			}))
			.filter((m) => m.text)
	);

	const driver = new CoreChatDriver({
		onStateChange: (id, state) => {
			if (id === conversationId) turn = state;
		},
		onReloadConversation: (id, data) => {
			if (id === conversationId) conversation = data;
		}
	});

	async function toBottom(): Promise<void> {
		await tick();
		if (list) list.scrollTop = list.scrollHeight;
	}

	$effect(() => {
		void shown.length;
		void turn.streamingText;
		void toBottom();
	});

	onMount(() => {
		driver.start();
		// Stops reading aloud when the chat goes (New chat, sign out).
		const stop = () => stopSpeaking();
		// A stream opened for the last chat would show nothing of this one.
		stopCoreEventBridge();
		void startCoreEventBridge();
		void driver.reload(conversationId).catch(() => {});
		if (guestChat && !name) {
			const kept = storedName();
			if (kept === null) asking = true;
			else if (kept) void setGuestName(kept).catch(() => {});
		}
		return () => {
			stop();
			driver.stop();
		};
	});

	async function giveName(value: string): Promise<void> {
		asking = false;
		storeName(value.trim());
		if (value.trim()) {
			await setGuestName(value.trim()).catch((e: unknown) => (notice = errMessage(e)));
		}
	}

	async function send(): Promise<void> {
		const text = draft.trim();
		if (!text || turn.busy) return;
		draft = '';
		notice = null;
		try {
			await driver.sendChatTurn({ conversationId, content: text });
		} catch {
			// The driver shows why, and the message goes back in the box.
			draft = text;
		}
	}

	/** The answer being read aloud, and its player. */
	let speaking = $state<number | null>(null);
	let player: HTMLAudioElement | null = null;
	let loadingSpeech = $state(false);

	function stopSpeaking(): void {
		player?.pause();
		player = null;
		speaking = null;
	}

	/** Read an answer aloud on the computer Haruspex runs on (`/api/v1/speak`). */
	async function listen(id: number, text: string): Promise<void> {
		if (speaking === id) {
			stopSpeaking();
			return;
		}
		stopSpeaking();
		speaking = id;
		loadingSpeech = true;
		notice = null;
		try {
			const res = await fetch('/api/v1/speak', {
				method: 'POST',
				credentials: 'same-origin',
				headers: { 'Content-Type': 'application/json', 'X-Haruspex': '1' },
				body: JSON.stringify({ text: stripMarkdownForTTS(text).slice(0, 4000) })
			});
			if (!res.ok) {
				const body = (await res.json().catch(() => ({}))) as { error?: string };
				throw new Error(body.error || 'Speech isn’t available.');
			}
			const url = URL.createObjectURL(await res.blob());
			if (speaking !== id) {
				URL.revokeObjectURL(url);
				return;
			}
			const audio = new Audio(url);
			audio.onended = () => {
				URL.revokeObjectURL(url);
				if (player === audio) stopSpeaking();
			};
			player = audio;
			await audio.play();
		} catch (e) {
			notice = errMessage(e);
			stopSpeaking();
		} finally {
			loadingSpeech = false;
		}
	}

	async function newChat(): Promise<void> {
		notice = null;
		try {
			await startGuestNewChat();
		} catch (e) {
			notice = errMessage(e);
		}
	}
</script>

<main class="guest-shell">
	<header class="guest-header">
		<h1>{conversation?.title || 'Shared chat'}</h1>
		<div class="actions">
			{#if guestChat}
				<button type="button" onclick={() => void newChat()} disabled={turn.busy}>New chat</button>
			{:else}
				<button type="button" onclick={() => void logoutRemoteSession()}>Sign out</button>
			{/if}
		</div>
	</header>

	{#if asking}
		<form
			class="name-prompt"
			onsubmit={(e) => {
				e.preventDefault();
				void giveName(nameDraft);
			}}
		>
			<label for="guest-name">Your name, so the owner knows who's asking.</label>
			<div class="row">
				<input id="guest-name" type="text" maxlength="40" bind:value={nameDraft} />
				<button type="submit" disabled={!nameDraft.trim()}>OK</button>
				<button type="button" class="quiet" onclick={() => void giveName('')}>Skip</button>
			</div>
		</form>
	{/if}

	<section class="guest-messages" bind:this={list} aria-live="polite">
		{#if !shown.length && !turn.busy}
			<p class="empty">Ask anything. Answers can search the web.</p>
		{/if}
		{#each shown as msg (msg.id)}
			<article class="msg msg-{msg.role}">
				{#if msg.role === 'assistant'}
					<!-- eslint-disable-next-line svelte/no-at-html-tags -- renderMarkdown sanitizes -->
					<div class="body markdown">{@html renderMarkdown(msg.text)}</div>
					<button
						type="button"
						class="listen"
						aria-pressed={speaking === msg.id}
						onclick={() => void listen(msg.id, msg.text)}
						disabled={loadingSpeech && speaking !== msg.id}
					>
						{speaking === msg.id ? (loadingSpeech ? 'Loading…' : 'Stop') : 'Listen'}
					</button>
				{:else}
					<div class="body">{msg.text}</div>
				{/if}
			</article>
		{/each}
		{#if turn.busy}
			<article class="msg msg-assistant streaming">
				{#if turn.activeStepLabel}
					<p class="step">{turn.activeStepLabel}</p>
				{/if}
				{#if turn.streamingText}
					<!-- eslint-disable-next-line svelte/no-at-html-tags -- renderMarkdown sanitizes -->
					<div class="body markdown">{@html renderMarkdown(turn.streamingText)}</div>
				{:else if !turn.activeStepLabel}
					<p class="step">Thinking…</p>
				{/if}
			</article>
		{/if}
		{#if turn.error || notice}
			<p class="error" role="alert">{turn.error ?? notice}</p>
		{/if}
	</section>

	<form
		class="guest-composer"
		onsubmit={(e) => {
			e.preventDefault();
			void send();
		}}
	>
		<textarea
			bind:value={draft}
			rows="2"
			placeholder="Message…"
			aria-label="Message"
			disabled={turn.busy}
			onkeydown={(e) => {
				if (e.key === 'Enter' && !e.shiftKey) {
					e.preventDefault();
					void send();
				}
			}}></textarea>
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
		gap: 0.75rem;
		padding: 0.75rem 1rem;
		border-bottom: 1px solid var(--border-color, #2c313c);
	}
	.guest-header h1 {
		margin: 0;
		font-size: 1rem;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
	button {
		background: transparent;
		border: 1px solid var(--border-color, #2c313c);
		color: inherit;
		padding: 0.4rem 0.8rem;
		border-radius: 6px;
		cursor: pointer;
		font: inherit;
	}
	button:disabled {
		opacity: 0.5;
		cursor: default;
	}
	.name-prompt {
		padding: 0.75rem 1rem;
		border-bottom: 1px solid var(--border-color, #2c313c);
	}
	.name-prompt label {
		display: block;
		margin-bottom: 0.4rem;
	}
	.row {
		display: flex;
		gap: 0.5rem;
	}
	.row input {
		flex: 1;
		min-width: 0;
	}
	.quiet {
		border-color: transparent;
	}
	.guest-messages {
		flex: 1;
		overflow-y: auto;
		padding: 1rem;
		display: flex;
		flex-direction: column;
		gap: 0.75rem;
	}
	.empty {
		margin: auto;
		opacity: 0.65;
	}
	.msg {
		padding: 0.75rem 1rem;
		border-radius: 10px;
		background: var(--bg-secondary, #1a1d24);
		max-width: 100%;
		overflow-wrap: anywhere;
	}
	.msg-user {
		align-self: flex-end;
		background: var(--accent-muted, #1e3a5f);
	}
	.msg-user .body {
		white-space: pre-wrap;
	}
	.markdown :global(p:first-child) {
		margin-top: 0;
	}
	.markdown :global(p:last-child) {
		margin-bottom: 0;
	}
	.markdown :global(pre) {
		overflow-x: auto;
	}
	.listen {
		margin-top: 0.5rem;
		padding: 0.2rem 0.6rem;
		font-size: 0.8rem;
	}
	.step {
		margin: 0 0 0.4rem;
		font-size: 0.85rem;
		opacity: 0.7;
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
	input,
	textarea {
		padding: 0.6rem 0.85rem;
		border-radius: 8px;
		border: 1px solid var(--border-color, #2c313c);
		background: var(--bg-secondary, #1a1d24);
		color: inherit;
		font: inherit;
	}
	textarea {
		flex: 1;
		resize: none;
	}
	.guest-composer button[type='submit'] {
		background: var(--accent, #4f86f7);
		border-color: var(--accent, #4f86f7);
		color: #fff;
		font-weight: 600;
	}
</style>
