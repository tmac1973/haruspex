<script lang="ts">
	/**
	 * A text editor for markdown and code: CodeMirror, loaded on first use.
	 *
	 * `value` is the starting text and any later replacement from outside (a
	 * different file opened); typing reports through `onchange` rather than
	 * writing back, so the parent decides what counts as saved.
	 */
	import { onMount } from 'svelte';
	import type { EditorHandle } from '#lib/editor/codemirror.ts';
	import { errMessage } from '#lib/utils/error.ts';

	interface Props {
		value: string;
		onchange?: (value: string) => void;
		onsave?: () => void;
		readonly?: boolean;
		label?: string;
		/** The file's path, for its highlighter; none means markdown. */
		path?: string;
		/** Take the keyboard on load. Off when stepping through a folder, so the arrow keys keep stepping. */
		autofocus?: boolean;
		/** Put the cursor on this line (1-based) and scroll to it; each new object moves again. */
		goTo?: { line: number } | null;
		/** Told once `goTo` is done, so a remount doesn't move there again. */
		onwent?: () => void;
	}
	let {
		value,
		onchange,
		onsave,
		readonly = false,
		label = 'Editor',
		path,
		autofocus = true,
		goTo = null,
		onwent
	}: Props = $props();

	let host: HTMLDivElement;
	let editor = $state<EditorHandle | null>(null);
	let failed = $state('');

	onMount(() => {
		let gone = false;
		void import('#lib/editor/codemirror.ts')
			.then(({ createEditor }) => {
				if (gone) return;
				editor = createEditor(host, {
					doc: value,
					readonly,
					path,
					onChange: (v) => onchange?.(v),
					onSave: () => onsave?.()
				});
				if (autofocus) editor.focus();
			})
			.catch((e) => (failed = errMessage(e)));
		return () => {
			gone = true;
			editor?.destroy();
		};
	});

	// A new `value` from outside replaces the text; the editor's own edits
	// already match it, so this only fires for a genuinely different document.
	$effect(() => {
		const next = value;
		if (editor && editor.getValue() !== next) editor.setValue(next);
	});

	// After the text above, so the line is there to go to.
	let wentTo: { line: number } | null = null;
	$effect(() => {
		const at = goTo;
		if (!editor || !at || at === wentTo) return;
		wentTo = at;
		editor.goToLine(at.line);
		onwent?.();
	});
</script>

{#if failed}
	<p class="failed">The editor could not load: {failed}</p>
{/if}
<div class="code-editor" bind:this={host} role="group" aria-label={label}></div>

<style>
	.code-editor {
		height: 100%;
		min-height: 0;
		border: 1px solid var(--border);
		border-radius: 6px;
		overflow: hidden;
	}
	.failed {
		color: var(--danger, #ef4444);
		font-size: 0.85rem;
	}
</style>
