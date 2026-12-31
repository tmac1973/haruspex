<script lang="ts">
	/**
	 * The folder picker in a browser (Remote control), which has no system
	 * dialog: it walks the folders of the computer Haruspex runs on
	 * (`FolderBrowser`). Opened through `pickFolder()`.
	 */
	import FolderBrowser from '#lib/components/FolderBrowser.svelte';
	import Modal from '#lib/components/Modal.svelte';
	import ModalButton from '#lib/components/ModalButton.svelte';
	import { rpc } from '#lib/ipc/rpc.ts';
	import type { HostFolderListing } from '#lib/ipc/gen/HostFolderListing.ts';
	import { finishHostPicker, hostPickerRequest } from '#lib/ipc/pickFolder.svelte.ts';
	import { errMessage } from '#lib/utils/error.ts';

	const req = $derived(hostPickerRequest());

	let browser = $state<{ load: (path: string | undefined) => Promise<boolean> }>();
	let listing = $state<HostFolderListing | null>(null);
	let error = $state<string | null>(null);
	let loading = $state(false);
	/** The New folder name while its field is open, else null. */
	let newName = $state<string | null>(null);
	let creating = $state(false);

	/** A folder's page; the New folder field closes with the one it was for. */
	async function list(path: string | undefined, showHidden: boolean): Promise<HostFolderListing> {
		const next = await rpc.host_folder_list({ path, showHidden });
		newName = null;
		return next;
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
			await browser?.load(made);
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
</script>

<Modal
	open={req !== null}
	title={req?.title || 'Choose a folder'}
	labelledBy="host-folder-picker-title"
	dismissable
	onclose={() => finishHostPicker(null)}
	maxWidth={520}
>
	{#key req}
		<FolderBrowser
			bind:this={browser}
			bind:page={listing}
			bind:loading
			bind:error
			{list}
			start={req?.defaultPath}
		>
			{#snippet links(page)}
				{#each page.roots as r, i (r)}
					<button type="button" class="link" onclick={() => void browser?.load(r)}>
						{i === 0 && r !== '/' && !/^[A-Z]:\\$/.test(r) ? 'Home' : r}
					</button>
				{/each}
				<button
					type="button"
					class="link new-folder"
					disabled={loading || newName !== null}
					title="Make a folder in {page.path}"
					onclick={() => (newName = '')}
				>
					New folder
				</button>
			{/snippet}
			{#snippet form()}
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
			{/snippet}
		</FolderBrowser>
	{/key}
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

	/* Then the Hidden switch, beside it. */
	.new-folder {
		margin-left: auto;
	}

	.new-folder ~ :global(.hidden-toggle) {
		margin-left: 10px;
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
