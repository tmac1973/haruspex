<script lang="ts">
	/**
	 * A notebook's own agent chat, beside the notebook. Kept with the
	 * notebook; the agent sees the notebook's cards every turn. Documents
	 * dropped here are read into the message and kept for the agent to attach.
	 * On a phone it takes the whole tab.
	 */
	import { untrack } from 'svelte';
	import { renderMarkdown } from '#lib/markdown.ts';
	import { appendPhrase } from '#lib/audio/dictation.ts';
	import { notebookTarget } from '#lib/audio/conversation/notebookTarget.ts';
	import type { DictationTarget } from '#lib/audio/voiceCapture.svelte.ts';
	import MicButton from '#lib/components/MicButton.svelte';
	import ThinkingIndicator from '#lib/components/ThinkingIndicator.svelte';
	import CheckpointBar from '#lib/components/CheckpointBar.svelte';
	import WorkingDirButton from '#lib/components/WorkingDirButton.svelte';
	import { liveNotebookFolder, setNotebookFolder } from '#lib/notebooks/chatFolder.ts';
	import { startDragResize } from '#lib/utils/dragResize.ts';
	import { persistItem } from '#lib/persist.ts';
	import { fileDropTarget } from '#lib/utils/fileDrop.ts';
	import { BottomFollower } from '#lib/utils/followBottom.svelte.ts';
	import {
		attachDocument,
		readerFor,
		splitDocuments,
		splitPath,
		withoutDocumentText,
		type MessageDocument
	} from '#lib/notebooks/droppedFiles.ts';
	import {
		clearNotebookChat,
		getNotebookChat,
		loadNotebookChat,
		resolveNotebookCheckpoint,
		sendNotebookChat,
		steerNotebookChat,
		stopNotebookChat,
		takeReturnedNotebookChat,
		type NotebookChatMessage
	} from '#lib/notebooks/notebookChat.svelte.ts';
	import { showToast } from '#lib/stores/toasts.svelte.ts';
	import type { PeerNotebookChat } from '#lib/notebooks/backend.svelte.ts';
	import { errMessage } from '#lib/utils/error.ts';

	interface Props {
		notebookId: string;
		title: string;
		onclose: () => void;
		/** Another computer's notebook: its chat runs there. */
		peer?: PeerNotebookChat | null;
	}

	let { notebookId, title, onclose, peer = null }: Props = $props();

	const chat = $derived(peer ? peer.view : getNotebookChat(notebookId));
	const messages: NotebookChatMessage[] = $derived(chat.messages);
	const checkpoint = $derived(peer ? null : getNotebookChat(notebookId).checkpoint);
	let draft = $state('');
	/** Documents to send with the next message. */
	let docs = $state<MessageDocument[]>([]);
	let reading = $state(0);
	let fileOver = $state(false);
	const follow = new BottomFollower();
	follow.resumeOnSend(() => chat.messages);

	// The panel's width: dragged at its left edge, kept for next time.
	const WIDTH_KEY = 'haruspex.notebookChatWidth';
	const MIN_WIDTH = 300;
	// The notebook beside it keeps 560px with the list; in a narrow window
	// (the 800px a first start opens at) the panel gives way down to this.
	const NARROW_WIDTH = 240;
	const maxWidth = () => Math.max(MIN_WIDTH, window.innerWidth - 560);
	function savedWidth(): number {
		try {
			const w = Number(localStorage.getItem(WIDTH_KEY));
			return Number.isFinite(w) && w > 0 ? Math.min(Math.max(w, MIN_WIDTH), maxWidth()) : 380;
		} catch {
			return 380;
		}
	}
	let width = $state(savedWidth());
	let windowWidth = $state(window.innerWidth);
	const shownWidth = $derived(Math.min(width, Math.max(NARROW_WIDTH, windowWidth - 560)));

	function startResize(event: MouseEvent) {
		// On the right: dragging its edge left widens it.
		startDragResize(event, {
			width: shownWidth,
			widens: 'left',
			clamp: (w) => Math.max(MIN_WIDTH, Math.min(maxWidth(), w)),
			onResize: (w) => (width = w),
			onDone: (w) => {
				try {
					persistItem(WIDTH_KEY, String(Math.round(w)));
				} catch {
					// a convenience only
				}
			}
		});
	}

	$effect(() => {
		if (!peer) void loadNotebookChat(notebookId);
	});

	/** Put messages that no turn took back into the box, ahead of anything typed since. */
	function putBack(messages: string[]) {
		const back = messages.map(splitDocuments);
		draft = [...back.map((b) => b.text), draft].filter((t) => t.trim()).join('\n\n');
		docs = [...back.flatMap((b) => b.docs), ...docs];
	}

	$effect(() => {
		if (peer || getNotebookChat(notebookId).returned.length === 0) return;
		untrack(() => putBack(takeReturnedNotebookChat(notebookId)));
	});

	// Another notebook's chat opens at its newest message.
	$effect(() => {
		void notebookId;
		untrack(() => follow.resume());
	});

	async function onFiles(paths: string[]) {
		if (peer) {
			showToast('Drop documents on the computer this notebook is on.', { kind: 'info' });
			return;
		}
		for (const path of paths) {
			const { name } = splitPath(path);
			if (!readerFor(name)) {
				showToast(`${name}: drop pictures and other files on the notebook to keep them.`, {
					kind: 'info'
				});
				continue;
			}
			reading++;
			try {
				const { block } = await attachDocument(path);
				docs = [...docs, { name, block }];
			} catch (e) {
				showToast(`${name}: ${errMessage(e)}`, { kind: 'error' });
			} finally {
				reading--;
			}
		}
	}

	/** Another computer's agent takes no message while it works. */
	const takesMessage = $derived(!chat.busy || !peer);

	/**
	 * Send `text` with the documents, to the running turn when there is one.
	 * False, and nothing sent, while a document is being read or the agent
	 * takes no message.
	 */
	function submit(text: string): boolean {
		if (reading > 0 || !takesMessage) return false;
		const message = [text.trim(), ...docs.map((d) => d.block)].filter(Boolean).join('\n\n');
		if (!message) return true;
		docs = [];
		if (peer) void peer.send(message).then((taken) => taken || putBack([message]));
		else if (chat.busy) void steerNotebookChat(notebookId, message);
		else void sendNotebookChat(notebookId, message);
		return true;
	}

	/** Send the box. */
	function send(): boolean {
		if (!submit(draft)) return false;
		draft = '';
		return true;
	}

	/** Send what push-to-talk heard, or keep it in the box when it can't go now. */
	function say(text: string) {
		if (!submit(text)) draft = appendPhrase(draft, text).text;
	}

	/** Constant listening dictates here; a running turn takes the send as steering. */
	const dictation: DictationTarget = {
		getText: () => draft,
		setText: (t) => {
			draft = t;
		},
		send: async () => send()
	};
</script>

<svelte:window bind:innerWidth={windowWidth} />

<aside
	style="width: {shownWidth}px"
	class="panel"
	class:file-over={fileOver}
	aria-label="Notebook chat"
	use:fileDropTarget={{ onFiles: (p) => void onFiles(p), onDragChange: (o) => (fileOver = o) }}
>
	<button
		class="resize-handle"
		onmousedown={startResize}
		aria-label="Drag to resize the chat"
		title="Drag to resize"
	></button>
	<header>
		<h3 title="Ask about {title}">Ask about this notebook</h3>
		<div class="tools">
			{#if !peer}
				<WorkingDirButton
					compact
					workingDir={liveNotebookFolder(notebookId)}
					onPick={(dir) => setNotebookFolder(notebookId, dir)}
					onClear={() => setNotebookFolder(notebookId, null)}
					emptyTitle="Pick a folder for the agent to read and write in. Without one, files it makes are kept in this notebook."
				/>
			{/if}
			{#if chat.messages.length > 0 && !chat.busy && !peer}
				<button
					class="mini"
					onclick={() => void clearNotebookChat(notebookId)}
					title="Start this chat over; the notebook stays as it is"
				>
					Clear
				</button>
			{/if}
			<button class="mini" onclick={onclose} aria-label="Hide the chat" title="Hide the chat">
				»
			</button>
		</div>
	</header>
	<div class="log" {@attach follow.attach}>
		{#if chat.messages.length === 0 && !chat.busy}
			<p class="hint">
				Ask the agent to organize, research or add to this notebook. Drop a PDF, Word or spreadsheet
				file here to work from it.
			</p>
		{/if}
		{#each messages as m, i (i)}
			<div class={['msg', m.role]}>
				{#if m.role === 'user'}
					<p
						class:waiting={m.waiting}
						title={m.waiting ? 'Given to the agent at its next step.' : undefined}
					>
						{withoutDocumentText(m.content)}
					</p>
				{:else}
					<div class="markdown">{@html renderMarkdown(m.content)}</div>
				{/if}
			</div>
		{/each}
		{#if chat.busy}
			<div class="msg assistant">
				{#if chat.streaming}
					<div class="markdown">{@html renderMarkdown(chat.streaming)}</div>
				{/if}
				{#if !checkpoint}
					<ThinkingIndicator bare caption={chat.step ?? 'Working…'} />
				{/if}
			</div>
		{/if}
		{#if checkpoint}
			<CheckpointBar
				event={checkpoint}
				onContinue={() => resolveNotebookCheckpoint(notebookId, { action: 'continue' })}
				onUnlimited={() => resolveNotebookCheckpoint(notebookId, { action: 'unlimited' })}
				onWrapUp={() => resolveNotebookCheckpoint(notebookId, { action: 'wrap_up' })}
			/>
		{/if}
		{#if chat.error}
			<p class="error">{chat.error}</p>
		{/if}
	</div>
	{#if docs.length > 0 || reading > 0}
		<div class="docs">
			{#each docs as d, i (i)}
				<span class="doc">
					📎 {d.name}
					<button
						aria-label="Remove {d.name}"
						onclick={() => (docs = docs.filter((_, j) => j !== i))}
					>
						×
					</button>
				</span>
			{/each}
			{#if reading > 0}<span class="doc">Reading…</span>{/if}
		</div>
	{/if}
	<div class="composer">
		<textarea
			bind:value={draft}
			placeholder={checkpoint
				? 'Guide the agent and resume…'
				: chat.busy && takesMessage
					? 'Steer the agent…'
					: 'Organize these notes…'}
			aria-label="Message"
			rows="3"
			onkeydown={(e) => {
				if (e.key === 'Enter' && !e.shiftKey) {
					e.preventDefault();
					send();
				}
			}}></textarea>
		<div class="actions">
			<div class="top">
				<MicButton
					onTranscription={say}
					{dictation}
					contextKey={notebookId}
					surface="notebook"
					conversationTarget={() => notebookTarget(notebookId)}
					elsewhere={!!peer}
				/>
				{#if chat.busy}
					<button
						class="send stop"
						onclick={() => (peer ? void peer.stop() : stopNotebookChat(notebookId))}
					>
						Stop
					</button>
				{/if}
			</div>
			{#if takesMessage}
				<button
					class="send"
					onclick={send}
					disabled={reading > 0 || (chat.busy && !draft.trim() && docs.length === 0)}
					title={chat.busy && !checkpoint
						? 'Sends to the running turn, which reads it at its next step'
						: undefined}
				>
					Send
				</button>
			{/if}
		</div>
	</div>
</aside>

<style>
	.panel {
		position: relative;
		display: flex;
		flex-direction: column;
		flex-shrink: 0;
		border-left: 1px solid var(--border);
		background: var(--bg-secondary);
		min-height: 0;
	}

	.panel.file-over {
		outline: 2px dashed var(--accent);
		outline-offset: -6px;
	}

	header {
		display: flex;
		align-items: center;
		justify-content: space-between;
		padding: 10px 12px 6px;
	}

	h3 {
		margin: 0;
		font-size: 0.95rem;
	}

	.tools {
		display: flex;
		align-items: center;
		gap: 4px;
	}

	.mini {
		border: none;
		background: none;
		color: var(--text-secondary);
		cursor: pointer;
		padding: 2px 6px;
		border-radius: 4px;
		font-size: 0.82rem;
	}

	.mini:hover {
		color: var(--text-primary);
		background: var(--bg-primary);
	}

	.log {
		flex: 1;
		min-height: 0;
		overflow-y: auto;
		padding: 4px 12px;
	}

	.hint {
		color: var(--text-muted);
		font-size: 0.85rem;
	}

	.msg {
		margin: 8px 0;
		font-size: 0.88rem;
		line-height: 1.45;
	}

	.msg.user p {
		margin: 0;
		padding: 6px 10px;
		border-radius: 8px;
		background: var(--user-bubble);
		white-space: pre-wrap;
		word-break: break-word;
	}

	/* Sent, and not read by the agent yet. */
	.msg.user p.waiting {
		border: 1px dashed var(--border-strong);
		opacity: 0.85;
	}

	.error {
		color: var(--error-text);
		font-size: 0.85rem;
	}

	.docs {
		display: flex;
		flex-wrap: wrap;
		gap: 4px;
		padding: 4px 12px;
	}

	.doc {
		border: 1px solid var(--border);
		border-radius: 10px;
		padding: 1px 8px;
		font-size: 0.75rem;
		background: var(--bg-primary);
	}

	.doc button {
		border: none;
		background: none;
		color: var(--text-secondary);
		cursor: pointer;
		padding: 0 2px;
	}

	.composer {
		display: flex;
		gap: 6px;
		padding: 8px 12px 12px;
	}

	/* The mic over Send, with Stop beside it while the agent works, so the box
	   keeps its width in a narrow panel. */
	.actions {
		display: flex;
		flex-direction: column;
		justify-content: space-between;
		gap: 6px;
	}

	.actions .top {
		display: flex;
		justify-content: center;
		gap: 6px;
	}

	.actions :global(.mic-btn) {
		width: 32px;
		height: 32px;
	}

	textarea {
		flex: 1;
		min-width: 0;
		resize: none;
		border: 1px solid var(--border);
		border-radius: 8px;
		background: var(--bg-input);
		color: var(--text-primary);
		font: inherit;
		font-size: 0.88rem;
		padding: 6px 8px;
	}

	.send {
		border: none;
		border-radius: 8px;
		background: var(--accent);
		color: var(--accent-contrast);
		cursor: pointer;
		padding: 6px 12px;
	}

	.send:disabled {
		opacity: 0.5;
	}

	.send.stop {
		background: var(--bg-raised);
		color: var(--text-primary);
		border: 1px solid var(--border);
	}

	.resize-handle {
		position: absolute;
		left: -3px;
		top: 0;
		bottom: 0;
		z-index: 5;
		width: 6px;
		padding: 0;
		border: 0;
		background: transparent;
		cursor: col-resize;
	}

	.resize-handle:hover,
	.resize-handle:active {
		background: color-mix(in srgb, var(--accent) 40%, transparent);
	}

	@media (max-width: 720px) {
		.panel {
			position: absolute;
			inset: 0;
			/* Above the cards and their menus, below Settings. */
			z-index: 15;
			box-sizing: border-box;
			/* Over the width it has beside a notebook. */
			min-width: 100%;
		}

		.resize-handle {
			display: none;
		}

		.actions :global(.mic-btn) {
			width: 40px;
			height: 40px;
		}

		.send {
			min-height: 40px;
		}
	}
</style>
