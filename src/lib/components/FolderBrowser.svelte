<script lang="ts" module>
	/** One folder, as the server lists it. */
	export interface FolderPage {
		path: string;
		/** The folder above; null where browsing stops. */
		parent: string | null;
		folders: string[];
		/** Its files, where the caller shows them. */
		files?: { name: string; size: number }[];
		truncated: boolean;
	}

	/** `name` in `dir`, spelled as `dir` is. */
	export function joinPath(dir: string, name: string): string {
		if (!dir) return name;
		const sep = dir.includes('\\') && !dir.includes('/') ? '\\' : '/';
		return dir.endsWith(sep) ? dir + name : dir + sep + name;
	}
</script>

<script lang="ts" generics="Page extends FolderPage">
	/**
	 * Walks folders on the computer Haruspex runs on, one level at a time, for
	 * a browser: the folder picker (`HostFolderPickerModal`) and a Code
	 * session's files (`SessionFilesModal`). `list` asks for a folder; without
	 * a path, for the one to start at.
	 */
	import type { Snippet } from 'svelte';
	import { errMessage } from '#lib/utils/error.ts';
	import { formatBytes } from '#lib/utils/format.ts';

	interface Props {
		list: (path: string | undefined, showHidden: boolean) => Promise<Page>;
		/** Where to start; where `list` starts when it isn't there any more. */
		start?: string;
		page?: Page | null;
		loading?: boolean;
		error?: string | null;
		/** In the path field while it is empty. */
		placeholder?: string;
		hiddenLabel?: string;
		empty?: string;
		/** Before the Hidden switch: places to jump to, and other actions. */
		links?: Snippet<[Page]>;
		/** Between those and the list. */
		form?: Snippet;
		onfile?: (path: string) => void;
		/** Gives every row a Download button. */
		ondownload?: (path: string, folder: boolean) => void;
	}

	let {
		list,
		start,
		page = $bindable(null),
		loading = $bindable(false),
		error = $bindable(null),
		placeholder,
		hiddenLabel = 'Hidden folders',
		empty = 'No folders here.',
		links,
		form,
		onfile,
		ondownload
	}: Props = $props();

	let typed = $state('');
	let showHidden = $state(false);
	/** Drops a slow answer once a newer request has gone out. */
	let seq = 0;

	export async function load(path: string | undefined): Promise<boolean> {
		const mine = ++seq;
		loading = true;
		error = null;
		try {
			const next = await list(path, showHidden);
			if (mine !== seq) return false;
			page = next;
			typed = next.path;
			return true;
		} catch (e) {
			if (mine === seq) error = errMessage(e);
			return false;
		} finally {
			if (mine === seq) loading = false;
		}
	}

	// Each opening mounts this anew, so it starts here once.
	// svelte-ignore state_referenced_locally
	const from = start?.trim() || undefined;
	void load(from).then((ok) => {
		if (!ok && from) void load(undefined);
	});

	function go(e: SubmitEvent) {
		e.preventDefault();
		void load(typed.trim() || undefined);
	}

	function toggleHidden() {
		showHidden = !showHidden;
		void load(page?.path);
	}
</script>

{#snippet downloadButton(path: string, label: string, folder: boolean)}
	<button
		type="button"
		class="download"
		title={label}
		aria-label={label}
		onclick={() => ondownload?.(path, folder)}
	>
		<svg
			width="14"
			height="14"
			viewBox="0 0 24 24"
			fill="none"
			stroke="currentColor"
			stroke-width="2"
			stroke-linecap="round"
			stroke-linejoin="round"
			aria-hidden="true"
		>
			<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"></path>
			<path d="M7 10l5 5 5-5"></path>
			<path d="M12 15V3"></path>
		</svg>
	</button>
{/snippet}

<form class="path-row" onsubmit={go}>
	<button
		type="button"
		class="btn"
		disabled={page?.parent == null || loading}
		title="Up one folder"
		aria-label="Up one folder"
		onclick={() => void load(page?.parent ?? undefined)}
	>
		↑
	</button>
	<input
		type="text"
		bind:value={typed}
		{placeholder}
		aria-label="Folder path"
		spellcheck="false"
		autocomplete="off"
	/>
	<button type="submit" class="btn" disabled={loading}>Go</button>
</form>
{#if page}
	<div class="links">
		{@render links?.(page)}
		<label class="hidden-toggle">
			<input type="checkbox" checked={showHidden} onchange={toggleHidden} />
			{hiddenLabel}
		</label>
	</div>
{/if}
{@render form?.()}
{#if error}
	<p class="error" role="alert">{error}</p>
{/if}
<div class="list" role="group" aria-label={onfile ? 'Files' : 'Folders'} aria-busy={loading}>
	{#if page}
		{@const dir = page.path}
		{#each page.folders as name (name)}
			{@const path = joinPath(dir, name)}
			<div class="row">
				<button
					type="button"
					class="name"
					class:folder={!!onfile}
					title={path}
					onclick={() => void load(path)}
				>
					{name}{#if onfile}<span class="slash" aria-hidden="true">/</span>{/if}
				</button>
				{#if ondownload}{@render downloadButton(path, `Download ${name} as a zip`, true)}{/if}
			</div>
		{/each}
		{#each page.files ?? [] as file (file.name)}
			{@const path = joinPath(dir, file.name)}
			<div class="row">
				<button type="button" class="name" title={path} onclick={() => onfile?.(path)}>
					{file.name}
				</button>
				<span class="size">{formatBytes(file.size)}</span>
				{#if ondownload}{@render downloadButton(path, `Download ${file.name}`, false)}{/if}
			</div>
		{/each}
		{#if !page.folders.length && !page.files?.length}
			<p class="empty">{empty}</p>
		{/if}
		{#if page.truncated}
			<p class="empty">More than shown here. Type a path to go further.</p>
		{/if}
	{/if}
</div>

<style>
	.path-row {
		display: flex;
		gap: 6px;
		margin: 8px 0 6px;
	}

	.path-row input {
		flex: 1;
		min-width: 0;
		padding: 5px 8px;
		background: var(--bg-secondary);
		border: 1px solid var(--border);
		border-radius: 6px;
		color: var(--text-primary);
		font-family: var(--font-mono, monospace);
		font-size: 0.8rem;
	}

	.path-row input:focus {
		outline: none;
		border-color: var(--accent);
	}

	.links {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 4px 10px;
		margin-bottom: 6px;
		font-size: 0.8rem;
	}

	.hidden-toggle {
		margin-left: auto;
		display: flex;
		align-items: center;
		gap: 4px;
		color: var(--text-secondary);
	}

	.list {
		display: flex;
		flex-direction: column;
		height: min(320px, calc(100vh - 260px));
		overflow-y: auto;
		border: 1px solid var(--border);
		border-radius: 6px;
	}

	.row {
		flex-shrink: 0;
		display: flex;
		align-items: center;
	}

	.row + .row {
		border-top: 1px solid var(--border);
	}

	.row:hover,
	.row:focus-within {
		background: var(--bg-secondary);
	}

	.name {
		flex: 1;
		min-width: 0;
		appearance: none;
		background: none;
		border: none;
		text-align: left;
		padding: 6px 10px;
		color: var(--text-primary);
		font: inherit;
		font-size: 0.85rem;
		cursor: pointer;
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.name:focus-visible {
		outline: none;
	}

	/* Beside files, so a folder reads as one. */
	.name.folder {
		font-weight: 600;
	}

	.slash {
		font-weight: 400;
		color: var(--text-secondary);
	}

	.size {
		flex-shrink: 0;
		font-size: 0.75rem;
		color: var(--text-secondary);
	}

	.download {
		flex-shrink: 0;
		display: inline-flex;
		appearance: none;
		background: none;
		border: none;
		padding: 7px 10px;
		color: var(--text-secondary);
		cursor: pointer;
	}

	.download:hover,
	.download:focus-visible {
		color: var(--accent);
		outline: none;
	}

	.empty,
	.error {
		margin: 0;
		padding: 10px;
		font-size: 0.85rem;
		color: var(--text-secondary);
	}

	.error {
		margin: 0;
		padding: 10px;
		font-size: 0.85rem;
		color: var(--text-secondary);
	}

	.btn {
		appearance: none;
		padding: 5px 12px;
		background: var(--bg-secondary);
		border: 1px solid var(--border);
		border-radius: 6px;
		color: var(--text-primary);
		font: inherit;
		font-size: 0.85rem;
		cursor: pointer;
	}

	.btn:disabled {
		opacity: 0.5;
		cursor: default;
	}
</style>
