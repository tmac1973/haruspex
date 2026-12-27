<script lang="ts">
	import { onDestroy, onMount } from 'svelte';
	import {
		cancelVoiceCapture,
		constantListeningAvailable,
		getPendingPhrases,
		getVoiceCaptureStatus,
		isListeningOwner,
		registerDictationTarget,
		startListening,
		startVoiceCapture,
		stopAndTranscribe,
		stopListening,
		type DictationSurface,
		type DictationTarget
	} from '#lib/audio/voiceCapture.svelte.ts';
	import {
		getConversation,
		startConversation,
		stopConversation
	} from '#lib/audio/conversation/controller.svelte.ts';
	import { conversationAvailable } from '#lib/audio/conversation/io.ts';
	import { ELSEWHERE, type ConversationTarget } from '#lib/audio/conversation/target.ts';
	import { isTouchScreen } from '#lib/utils/touch.ts';

	interface Props {
		onTranscription: (text: string) => void;
		disabled?: boolean;
		/** The composer constant listening dictates into; without it there is no right-click menu. */
		dictation?: DictationTarget;
		/** The conversation or session the composer is for; listening stops when it changes. */
		contextKey?: string;
		/** Which tab's composer this is, so F2 and Shift+F2 can find it. */
		surface?: DictationSurface;
		/** What a spoken conversation from here talks to, asked for as it starts; without it the menu has none. */
		conversationTarget?: () => ConversationTarget;
		/** The composer is for another computer's chat or session, which no conversation can have. */
		elsewhere?: boolean;
	}

	let {
		onTranscription,
		disabled = false,
		dictation,
		contextKey,
		surface,
		conversationTarget,
		elsewhere = false
	}: Props = $props();

	const ownerToken = Symbol('mic-button');

	const status = $derived(getVoiceCaptureStatus());
	const recording = $derived(status === 'recording');
	const processing = $derived(status === 'processing');
	const downloading = $derived(status === 'downloading');
	// This button's constant listening, as opposed to another composer's.
	const mine = $derived(
		(status === 'listening' || status === 'paused') && isListeningOwner(ownerToken)
	);
	/** This window's conversation, whichever chat it is with. */
	const anyConversation = $derived(getConversation());
	/** The conversation, when it is with this composer's chat or session. */
	const conversation = $derived(
		anyConversation &&
			!elsewhere &&
			anyConversation.target.surface === surface &&
			anyConversation.target.key === contextKey
			? anyConversation
			: null
	);
	/** Another composer's conversation has the microphone, so this button can do nothing. */
	const taken = $derived(anyConversation !== null && !conversation);
	// One ring at a time: a hold, then a phrase being written down, then the rest.
	const pending = $derived(
		conversation ? conversation.transcribing && !conversation.held : mine && getPendingPhrases() > 0
	);
	const starting = $derived(conversation?.activity === 'starting');
	const ring = $derived(
		conversation && !pending && !starting
			? `talk-${conversation.held || conversation.paused ? 'held' : conversation.activity}`
			: ''
	);

	async function start() {
		if (conversation) {
			if (conversation.clickSilences) conversation.silence();
			else stopConversation();
			return;
		}
		if (mine) {
			void stopListening();
			return;
		}
		if (disabled || status !== 'idle') return;
		await startVoiceCapture();
	}

	async function stop() {
		if (status !== 'recording') return;
		const text = await stopAndTranscribe();
		if (text) onTranscription(text);
	}

	// Backing out of the gesture (Esc, focus loss, pointer leaving the
	// button) aborts the recording without transcribing.
	function cancel() {
		if (recording) void cancelVoiceCapture();
	}

	// Hold-to-talk on the keyboard mirrors the mouse gesture: Space/Enter
	// down starts recording (the `repeat` guard ignores key auto-repeat
	// while held), key up stops and transcribes. Esc aborts. Both
	// preventDefault so the browser's synthetic button click never fires.
	function onKeydown(event: KeyboardEvent) {
		if (event.key === ' ' || event.key === 'Enter') {
			event.preventDefault();
			if (!event.repeat) void start();
		} else if (event.key === 'Escape') {
			cancel();
		}
	}

	function onKeyup(event: KeyboardEvent) {
		if (event.key === ' ' || event.key === 'Enter') {
			event.preventDefault();
			void stop();
		}
	}

	/** Constant listening, which a browser doesn't offer: it records push-to-talk only. */
	const listenable = $derived(!!dictation && constantListeningAvailable());

	/** A spoken conversation can start here. */
	const talkable = $derived(!!conversationTarget && !elsewhere && conversationAvailable());
	/** The menu has the item, also where it can't be used. */
	const talkShown = $derived(talkable || (elsewhere && conversationAvailable()));

	const hasMenu = $derived(listenable || talkShown);
	/** A finger can't right-click, so there an arrow opens the menu. */
	const touch = isTouchScreen();

	// Right-click menu: constant listening and conversations, in place of the webview's own.
	let menu = $state<{ x: number; y: number } | null>(null);

	function openMenu(e: MouseEvent) {
		if (!hasMenu) return;
		e.preventDefault();
		// Or the window's handler closes it at once.
		e.stopPropagation();
		menu = { x: e.clientX, y: e.clientY };
	}

	/** Keep the menu in the window: the mic is at its bottom edge. */
	function placeMenu(el: HTMLElement) {
		const { width, height } = el.getBoundingClientRect();
		if (!menu) return;
		el.style.left = `${Math.max(4, Math.min(menu.x, window.innerWidth - width - 4))}px`;
		el.style.top = `${Math.max(4, Math.min(menu.y, window.innerHeight - height - 4))}px`;
	}

	function closeMenu() {
		menu = null;
	}

	function toggleListening() {
		closeMenu();
		if (mine) void stopListening();
		else if (dictation && status === 'idle') void startListening(ownerToken, dictation);
	}

	function toggleConversation() {
		closeMenu();
		if (conversation) stopConversation();
		else if (conversationTarget) void startConversation(conversationTarget);
	}

	// Switching conversation or session stops listening, so dictated text
	// never lands in the wrong composer.
	const UNSEEN = Symbol('unseen');
	let lastKey: string | undefined | typeof UNSEEN = UNSEEN;
	$effect(() => {
		const key = contextKey;
		if (lastKey !== UNSEEN && key !== lastKey && isListeningOwner(ownerToken)) {
			void stopListening();
		}
		lastKey = key;
	});

	let unregister: (() => void) | null = null;
	onMount(() => {
		if (surface && dictation) {
			unregister = registerDictationTarget(ownerToken, {
				surface,
				key: () => contextKey,
				target: dictation,
				say: (text) => onTranscription(text)
			});
		}
	});

	onDestroy(() => {
		unregister?.();
		if (isListeningOwner(ownerToken)) void stopListening();
	});

	/** What its menu has to start, in words. */
	const offers = $derived(
		[listenable && 'constant listening', talkable && 'a conversation'].filter(Boolean).join(' or ')
	);

	const title = $derived(
		conversation
			? `Conversation in “${conversation.target.label()}”: ${conversation.state} · click to ${conversation.clickSilences ? 'silence it' : 'turn it off'}`
			: anyConversation
				? `The conversation in “${anyConversation.target.label()}” uses the microphone`
				: downloading
					? 'Downloading speech model...'
					: mine && status === 'paused'
						? 'Paused while audio plays'
						: mine
							? 'Listening — click to stop. Say “send it” to send, “delete that” to undo.'
							: recording
								? 'Release to send'
								: processing
									? 'Transcribing...'
									: `Hold to talk (or hold F2)${offers ? ` · right-click for ${offers}` : ''}`
	);
</script>

<svelte:window
	onclick={closeMenu}
	onkeydown={(e) => e.key === 'Escape' && closeMenu()}
	onblur={closeMenu}
/>

<div class="mic-container">
	<button
		class={['mic-btn', ring]}
		class:recording
		class:listening={mine && status === 'listening'}
		class:paused={mine && status === 'paused'}
		class:pending
		class:processing={processing || downloading}
		class:starting
		disabled={(disabled && !mine && !conversation) || downloading || taken}
		aria-pressed={recording || mine || conversation !== null}
		onmousedown={(e) => e.button === 0 && void start()}
		onmouseup={(e) => e.button === 0 && void stop()}
		onmouseleave={cancel}
		onkeydown={onKeydown}
		onkeyup={onKeyup}
		onblur={cancel}
		oncontextmenu={openMenu}
		{title}
	>
		{#if processing || downloading || starting}
			<span class="spinner"></span>
		{:else}
			<svg
				width="18"
				height="18"
				viewBox="0 0 24 24"
				fill="none"
				stroke="currentColor"
				stroke-width="2"
			>
				<path d="M12 1a3 3 0 0 0-3 3v8a3 3 0 0 0 6 0V4a3 3 0 0 0-3-3z"></path>
				<path d="M19 10v2a7 7 0 0 1-14 0v-2"></path>
				<line x1="12" y1="19" x2="12" y2="23"></line>
				<line x1="8" y1="23" x2="16" y2="23"></line>
			</svg>
		{/if}
		{#if pending}
			<span class="pending-ring" aria-label="Transcribing"></span>
		{/if}
	</button>
	{#if touch && hasMenu}
		<button
			class="more"
			aria-label="More ways to talk"
			aria-haspopup="menu"
			aria-expanded={menu !== null}
			disabled={taken}
			onclick={openMenu}
		>
			<svg
				width="12"
				height="12"
				viewBox="0 0 24 24"
				fill="none"
				stroke="currentColor"
				stroke-width="3"
				aria-hidden="true"
			>
				<path d="M5 15l7-7 7 7"></path>
			</svg>
		</button>
	{/if}
	{#if menu}
		<div class="context-menu" role="menu" {@attach placeMenu}>
			{#if listenable}
				<button
					role="menuitemcheckbox"
					aria-checked={mine}
					onclick={toggleListening}
					disabled={!mine && status !== 'idle'}
					title="Dictate into this box until you click the mic again. Say “send it” to send, “delete that” to remove the last phrase."
				>
					<span class="check">{mine ? '✓' : ''}</span>Constant listening
				</button>
			{/if}
			{#if talkShown}
				<button
					role="menuitemcheckbox"
					aria-checked={conversation !== null}
					onclick={toggleConversation}
					disabled={!conversation && (elsewhere || status !== 'idle')}
					title={elsewhere
						? ELSEWHERE
						: 'Talk with Haruspex and hear its answers until you click the mic again.'}
				>
					<span class="check">{conversation ? '✓' : ''}</span>Conversation
				</button>
			{/if}
		</div>
	{/if}
</div>

<style>
	.mic-container {
		display: flex;
		align-items: center;
		gap: 8px;
		flex-shrink: 0;
	}

	.mic-btn {
		width: 40px;
		height: 40px;
		border-radius: 50%;
		border: 1px solid var(--border);
		background: var(--bg-secondary);
		color: var(--text-secondary);
		cursor: pointer;
		display: flex;
		align-items: center;
		justify-content: center;
		flex-shrink: 0;
		transition: all 0.15s;
	}

	/* Wider than it looks, for a finger. */
	.more {
		display: flex;
		align-items: center;
		justify-content: center;
		width: 28px;
		height: 40px;
		margin-left: -8px;
		padding: 0;
		border: 0;
		background: none;
		color: var(--text-secondary);
		cursor: pointer;
	}

	.more:disabled {
		opacity: 0.4;
	}

	@media (max-width: 720px) {
		.more {
			width: 40px;
		}
	}

	.mic-btn:hover:not(:disabled) {
		color: var(--text-primary);
		border-color: var(--text-secondary);
	}

	.mic-btn.recording {
		background: var(--error-text);
		border-color: var(--error-text);
		color: white;
		animation: pulse-record 1s ease-in-out infinite;
	}

	/* Always-on listening: a steady accent ring that breathes, unlike the red
	   recording pulse. */
	.mic-btn.listening {
		position: relative;
		border-color: var(--accent);
		color: var(--accent);
		box-shadow: 0 0 0 2px var(--accent);
		animation: breathe-listen 2s ease-in-out infinite;
	}

	.mic-btn.paused {
		position: relative;
		border-color: var(--accent);
		color: var(--accent);
		box-shadow: 0 0 0 2px color-mix(in srgb, var(--accent) 40%, transparent);
		opacity: 0.6;
	}

	/* A conversation: a thin ring that breathes while it listens, a thick one
	   while it hears you, a grey one while it works, and a full button while it
	   speaks. */
	.mic-btn.talk-listening {
		border-color: var(--accent);
		color: var(--accent);
		animation: breathe-listen 2s ease-in-out infinite;
	}

	.mic-btn.talk-hearing {
		border-color: var(--accent);
		color: var(--accent);
		background: var(--accent-soft);
		box-shadow: 0 0 0 4px var(--accent);
	}

	.mic-btn.talk-working {
		border-color: var(--text-secondary);
		color: var(--accent);
		box-shadow: 0 0 0 2px var(--text-muted);
	}

	.mic-btn.talk-speaking,
	.mic-btn.talk-speaking:hover:not(:disabled) {
		border-color: var(--accent);
		background: var(--accent);
		color: var(--accent-contrast);
		animation: breathe-listen 1s ease-in-out infinite;
	}

	.mic-btn.talk-asking {
		border-color: var(--accent);
		color: var(--accent);
		background: var(--accent-soft);
		animation: breathe-listen 1.2s ease-in-out infinite;
	}

	.mic-btn.talk-held {
		border-color: var(--accent);
		color: var(--accent);
		box-shadow: 0 0 0 2px color-mix(in srgb, var(--accent) 40%, transparent);
		opacity: 0.6;
	}

	/* The ring itself spins while a phrase is transcribed, at any size of button. */
	.mic-btn.pending {
		position: relative;
		border-color: var(--accent);
		color: var(--accent);
		box-shadow: none;
		animation: none;
	}

	.pending-ring {
		position: absolute;
		inset: -4px;
		border-radius: 50%;
		border: 3px solid color-mix(in srgb, var(--accent) 30%, transparent);
		border-top-color: var(--accent);
		animation: spin-ring 0.8s linear infinite;
	}

	.context-menu {
		position: fixed;
		background: var(--bg-primary);
		border: 1px solid var(--border);
		border-radius: 4px;
		box-shadow: 0 4px 12px rgba(0, 0, 0, 0.25);
		z-index: 100;
		min-width: 170px;
		padding: 4px 0;
	}

	.context-menu button {
		appearance: none;
		background: none;
		border: 0;
		color: var(--text-primary);
		padding: 6px 14px;
		font-size: 0.8rem;
		width: 100%;
		text-align: left;
		cursor: pointer;
	}

	.context-menu button:hover:not(:disabled) {
		background: var(--bg-secondary);
	}

	.context-menu button:disabled {
		opacity: 0.5;
		cursor: not-allowed;
	}

	@media (pointer: coarse) {
		.context-menu button {
			padding: 12px 16px;
			font-size: 0.95rem;
		}
	}

	.check {
		display: inline-block;
		width: 1.2em;
	}

	@keyframes breathe-listen {
		0%,
		100% {
			box-shadow: 0 0 0 2px var(--accent);
		}
		50% {
			box-shadow: 0 0 0 4px color-mix(in srgb, var(--accent) 45%, transparent);
		}
	}

	@keyframes spin-ring {
		to {
			transform: rotate(360deg);
		}
	}

	.mic-btn.processing {
		opacity: 0.7;
		cursor: wait;
	}

	/* A click turns it off again, however long a download takes. */
	.mic-btn.starting {
		opacity: 0.7;
	}

	.mic-btn:disabled {
		opacity: 0.4;
		cursor: not-allowed;
	}

	@keyframes pulse-record {
		0%,
		100% {
			transform: scale(1);
		}
		50% {
			transform: scale(1.1);
		}
	}
</style>
