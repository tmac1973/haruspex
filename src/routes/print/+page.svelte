<script lang="ts">
	/**
	 * A print window (`print-<id>`, opened by Rust's `print_open`): the
	 * document on a white page, and a toolbar the printout leaves out. It
	 * opens the print dialog once the pictures have loaded; Print opens it
	 * again. The root layout treats it as detached, so it runs none of the
	 * app's bootstrap.
	 */
	import { onMount, tick } from 'svelte';
	import { page } from '$app/state';
	import { invoke } from '@tauri-apps/api/core';
	import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow';
	import type { PrintDoc } from '#lib/ipc/gen/PrintDoc.ts';
	import '#lib/share/paper.css';
	import { sanitizeHtml } from '#lib/sanitize.ts';
	import { errMessage } from '#lib/utils/error.ts';

	let doc = $state<PrintDoc | null>(null);
	let missing = $state(false);
	let error = $state<string | null>(null);
	let paper = $state<HTMLElement | undefined>();

	async function print() {
		error = null;
		try {
			await invoke('print_run');
		} catch (e) {
			error = errMessage(e);
		}
	}

	/** Wait for every picture, so the dialog's preview has them. */
	async function picturesLoaded() {
		const imgs = [...(paper?.querySelectorAll('img') ?? [])];
		await Promise.all(imgs.map((img) => img.decode().catch(() => {})));
	}

	onMount(async () => {
		const id = page.url.searchParams.get('id') ?? '';
		try {
			doc = await invoke<PrintDoc | null>('print_document', { id });
		} catch (e) {
			error = errMessage(e);
		}
		if (!doc) {
			missing = error === null;
			return;
		}
		await tick();
		await picturesLoaded();
		await print();
	});
</script>

<div class="print-window">
	<div class="toolbar">
		<span class="title">{doc?.title ?? 'Print'}</span>
		{#if error}
			<span class="error-text">{error}</span>
		{/if}
		<button class="btn btn-primary" onclick={() => void print()} disabled={!doc}>Print…</button>
		<button class="btn" onclick={() => void getCurrentWebviewWindow().close()}>Close</button>
	</div>
	{#if doc}
		<article class="paper" bind:this={paper}>
			<!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitized here, and by the window that made it -->
			{@html sanitizeHtml(doc.html)}
		</article>
	{:else if missing}
		<p class="empty">This document is no longer here. Print it again from where it came from.</p>
	{/if}
</div>

<style>
	/* The app's root style pins the page to one screen; a printout runs on. */
	:global(html),
	:global(body) {
		height: auto;
		overflow: visible;
	}

	.print-window {
		min-height: 100vh;
		background: var(--bg-secondary);
	}

	.toolbar {
		position: sticky;
		top: 0;
		display: flex;
		align-items: center;
		gap: 8px;
		padding: 8px 12px;
		background: var(--bg-primary);
		border-bottom: 1px solid var(--border);
	}

	.title {
		flex: 1;
		font-weight: 600;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.empty {
		padding: 2rem;
		color: var(--text-secondary);
	}

	@media print {
		.toolbar {
			display: none;
		}

		.print-window {
			background: #fff;
		}
	}
</style>
