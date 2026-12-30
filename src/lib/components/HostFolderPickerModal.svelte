<script lang="ts">
	/**
	 * The folder picker in a browser (Remote control), which has no system
	 * dialog: it walks the folders of the computer Haruspex runs on, one
	 * level at a time. Opened through `pickFolder()`.
	 */
	import { untrack } from 'svelte';
	import Modal from '#lib/components/Modal.svelte';
	import ModalButton from '#lib/components/ModalButton.svelte';
	import { rpc } from '#lib/ipc/rpc.ts';
	import type { HostFolderListing } from '#lib/ipc/gen/HostFolderListing.ts';
	import { finishHostPicker, hostPickerRequest } from '#lib/ipc/pickFolder.svelte.ts';
	import { errMessage } from '#lib/utils/error.ts';

	const req = $derived(hostPickerRequest());

	let listing = $state<HostFolderListing | null>(null);
	let typed = $state('');
	let error = $state<string | null>(null);
	let loading = $state(false);
	let showHidden = $state(false);
	/** The New folder name while its field is open, else null. */
	let newName = $state<string | null>(null);
	let creating = $state(false);
	/** Drops a slow answer once a newer request has gone out. */
	let seq = 0;

	async function load(path: string | undefined): Promise<boolean> {
		const mine = ++seq;
		loading = true;
		error = null;
		try {
			const next = await rpc.host_folder_list({ path, showHidden });
			if (mine !== seq) return false;
			listing = next;
			typed = next.path;
			newName = null;
			return true;
		} catch (e) {
			if (mine === seq) error = errMessage(e);
			return false;
		} finally {
			if (mine === seq) loading = false;
		}
	}

	// Each opening starts where the caller asks, or at the first jump point. Only
	// `req` opens it: `load` reads `showHidden`, and tracking that here would
	// reset the toggle and jump back to the start on every click.
	$effect(() => {
		if (!req) return;
		const start = req.defaultPath?.trim() || undefined;
		untrack(() => {
			listing = null;
			showHidden = false;
			newName = null;
			void load(start).then((ok) => {
				if (!ok && start) void load(undefined);
			});
		});
	});

	function join(dir: string, name: string): string {
		const sep = dir.includes('\\') && !dir.includes('/') ? '\\' : '/';
		return dir.endsWith(sep) ? dir + name : dir + sep + name;
	}

	function go(e: SubmitEvent) {
		e.preventDefault();
		void load(typed.trim() || undefined);
	}

	/** Make the named folder here, then open it so it can be chosen. */
	async function createFolder(e: SubmitEvent) {
		e.preventDefault();
		const name = newName?.trim();
		if (!listing || !name || creating) return;
		creating = true;
		error = null;
		try {
			const made = await rpc.host_folder_create({ parent: listing.path, name });
			await load(made);
		} catch (err) {
			error = errMessage(err);
		} finally {
			creating = false;
		}
	}

	function newFolderKeydown(e: KeyboardEvent) {
		// Escape closes the field, not the whole picker.
		if (e.key === 'Escape') {
			e.preventDefault();
			e.stopPropagation();
			newName = null;
		}
	}

	function toggleHidden() {
		showHidden = !showHidden;
		void load(listing?.path);
	}
</script>

<Modal
	open={req !== null}
	title={req?.title || 'Choose a folder'}
	labelledBy="host-folder-picker-title"
	dismissable
	onclose={() => finishHostPicker(null)}
	maxWidth={520}
>
	<form class="path-row" onsubmit={go}>
		<button
			type="button"
			class="btn"
			disabled={!listing?.parent || loading}
			title="Up one folder"
			aria-label="Up one folder"
			onclick={() => void load(listing?.parent ?? undefined)}
		>
			↑
		</button>
		<input
			type="text"
			bind:value={typed}
			aria-label="Folder path"
			spellcheck="false"
			autocomplete="off"
		/>
		<button type="submit" class="btn" disabled={loading}>Go</button>
	</form>
	{#if listing}
		<div class="roots">
			{#each listing.roots as r, i (r)}
				<button type="button" class="link" onclick={() => void load(r)}>
					{i === 0 && r !== '/' && !/^[A-Z]:\\$/.test(r) ? 'Home' : r}
				</button>
			{/each}
			<button
				type="button"
				class="link new-folder"
				disabled={loading || newName !== null}
				title="Make a folder in {listing.path}"
				onclick={() => (newName = '')}
			>
				New folder
			</button>
			<label class="hidden-toggle">
				<input type="checkbox" checked={showHidden} onchange={toggleHidden} />
				Hidden folders
			</label>
		</div>
	{/if}
	{#if newName !== null}
		<form class="path-row" onsubmit={createFolder}>
			<!-- svelte-ignore a11y_autofocus -->
			<input
				type="text"
				bind:value={newName}
				aria-label="New folder name"
				placeholder="Folder name"
				spellcheck="false"
				autocomplete="off"
				autofocus
				onkeydown={newFolderKeydown}
			/>
			<button type="submit" class="btn" disabled={creating || !newName.trim()}>Make</button>
			<button type="button" class="btn" disabled={creating} onclick={() => (newName = null)}>
				Cancel
			</button>
		</form>
	{/if}
	{#if error}
		<p class="error" role="alert">{error}</p>
	{/if}
	<div class="list" role="group" aria-label="Folders" aria-busy={loading}>
		{#if listing}
			{#each listing.folders as name (name)}
				<button
					type="button"
					class="folder"
					title={join(listing.path, name)}
					onclick={() => listing && void load(join(listing.path, name))}
				>
					{name}
				</button>
			{:else}
				<p class="empty">No folders here.</p>
			{/each}
			{#if listing.truncated}
				<p class="empty">More folders than shown. Type a path to go further.</p>
			{/if}
		{/if}
	</div>
	<div class="button-row">
		<ModalButton
			disabled={!listing || loading}
			onclick={() => listing && finishHostPicker(listing.path)}
		>
			{#snippet title()}Choose this folder{/snippet}
			{#snippet subtitle()}{listing?.path ?? ''}{/snippet}
		</ModalButton>
		<ModalButton variant="subtle" onclick={() => finishHostPicker(null)}>
			{#snippet title()}Cancel{/snippet}
		</ModalButton>
	</div>
</Modal>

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

	.roots {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 4px 10px;
		margin-bottom: 6px;
		font-size: 0.8rem;
	}

	.link {
		appearance: none;
		background: none;
		border: none;
		padding: 0;
		color: var(--accent);
		cursor: pointer;
		font: inherit;
	}

	.link:disabled {
		opacity: 0.5;
		cursor: default;
	}

	.new-folder {
		margin-left: auto;
	}

	.new-folder + .hidden-toggle {
		margin-left: 10px;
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

	.folder {
		flex-shrink: 0;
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

	.folder + .folder {
		border-top: 1px solid var(--border);
	}

	.folder:hover,
	.folder:focus-visible {
		background: var(--bg-secondary);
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
		padding: 0 0 6px;
		color: var(--error-text);
	}

	.button-row {
		margin-top: 12px;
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
