<script lang="ts">
	/**
	 * A text card: markdown shown rendered, with clickable links. Edit opens
	 * it in a markdown editor; changes save a second after typing stops and
	 * when the editor loses focus.
	 */
	import { untrack } from 'svelte';
	import { renderMarkdown } from '#lib/markdown.ts';
	import { createEditor, type EditorHandle } from '#lib/editor/codemirror.ts';
	import EditConflict from '#lib/components/notebooks/cards/EditConflict.svelte';
	import { getLinkStatuses } from '#lib/stores/notebooks.svelte.ts';
	import { BodyDraft, hasUnsaved } from '#lib/notebooks/bodyDraft.svelte.ts';
	import type { CardViewProps } from '#lib/notebooks/cardKinds.ts';

	let { card, readonly = false }: CardViewProps = $props();

	// Typing that couldn't be saved last time opens again.
	let editing = $state(untrack(() => !readonly && hasUnsaved(card.id)));
	let host = $state<HTMLDivElement | null>(null);
	let draft = $state.raw<BodyDraft | null>(null);

	const html = $derived(renderMarkdown(card.body));
	let view = $state<HTMLDivElement | null>(null);

	// Broken links (the dead-link check) get a mark, the reason in its tooltip.
	$effect(() => {
		void html;
		const statuses = getLinkStatuses();
		if (!view) return;
		for (const a of view.querySelectorAll<HTMLAnchorElement>('a[href]')) {
			const s = statuses[a.getAttribute('href') ?? ''];
			const broken = s?.state === 'broken';
			a.classList.toggle('link-broken', broken);
			if (broken) a.title = `Broken link: ${s.status}`;
			else a.removeAttribute('title');
		}
	});

	function startEditing() {
		if (readonly) return;
		editing = true;
	}

	$effect(() => {
		if (!editing || !host) return;
		const el = host;
		// Made once per edit: a save changing card.body must not rebuild it.
		return untrack(() => {
			let editor: EditorHandle | null = null;
			const typing = new BodyDraft(
				() => card,
				(body) => editor?.setValue(body)
			);
			editor = createEditor(el, {
				path: 'card.md',
				doc: typing.text,
				onChange: (value) => typing.type(value),
				onSave: () => void typing.flush()
			});
			editor.focus();
			draft = typing;
			return () => {
				draft = null;
				void typing.stop();
				editor?.destroy();
			};
		});
	});

	// A change from elsewhere (an agent, History) reaches the editor.
	$effect(() => {
		void card.version;
		const typing = draft;
		untrack(() => typing?.follow());
	});

	/** Close the editor once its text is saved; until then the typing stays. */
	async function done() {
		if (await draft?.flush()) editing = false;
	}
</script>

{#if editing}
	<!-- svelte-ignore a11y_no_static_element_interactions -->
	<div
		class="editor"
		bind:this={host}
		onfocusout={(e) => {
			if (!host?.contains(e.relatedTarget as Node | null)) void draft?.flush();
		}}
		onkeydown={(e) => {
			if (e.key === 'Escape') {
				e.preventDefault();
				void done();
			}
		}}
	></div>
	{#if draft?.conflict}
		<EditConflict onmine={() => void draft?.keepMine()} onother={() => draft?.takeOther()}>
			<div class="markdown view readonly">{@html html}</div>
		</EditConflict>
	{:else}
		<div class="actions">
			<button class="done" onclick={() => void done()}>Done</button>
		</div>
	{/if}
{:else if card.body.trim()}
	<!-- svelte-ignore a11y_no_static_element_interactions -->
	<div
		bind:this={view}
		class="markdown view"
		class:readonly
		ondblclick={startEditing}
		title={readonly ? undefined : 'Double-click to edit'}
	>
		{@html html}
	</div>
	{#if !readonly}
		<div class="actions">
			<button class="link" onclick={startEditing}>Edit</button>
		</div>
	{/if}
{:else if !readonly}
	<button class="empty" onclick={startEditing}>Write something…</button>
{/if}

<style>
	.editor {
		min-height: 80px;
		max-height: 60vh;
		overflow: auto;
		border: 1px solid var(--border);
		border-radius: 6px;
		background: var(--bg-input);
	}

	.view {
		font-size: 0.92rem;
		line-height: 1.5;
		cursor: text;
	}

	.view.readonly {
		cursor: default;
	}

	.actions {
		display: flex;
		justify-content: flex-end;
		margin-top: 4px;
	}

	.done {
		padding: 4px 12px;
		border: none;
		border-radius: 6px;
		background: var(--accent);
		color: var(--accent-contrast);
		cursor: pointer;
		font-size: 0.85rem;
	}

	.link,
	.empty {
		border: none;
		background: none;
		color: var(--text-secondary);
		cursor: pointer;
		font-size: 0.8rem;
		padding: 2px 4px;
	}

	.empty {
		font-size: 0.9rem;
		font-style: italic;
	}

	.link:hover,
	.empty:hover {
		color: var(--accent);
	}
</style>
