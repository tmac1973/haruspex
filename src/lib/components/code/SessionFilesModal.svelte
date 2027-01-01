<script lang="ts">
	/**
	 * A Code session's folder in a browser, which has no file manager to open
	 * it in: walk it, read its text files, and download a file, or a folder
	 * as a zip.
	 */
	import FolderBrowser, { type FolderPage } from '#lib/components/FolderBrowser.svelte';
	import Modal from '#lib/components/Modal.svelte';
	import ModalButton from '#lib/components/ModalButton.svelte';
	import { folderName } from '#lib/code/sessionList.ts';
	import type { CodeSessionView } from '#lib/code/sessionView.ts';
	import { openRemoteFile } from '#lib/peers/remoteCodeSession.svelte.ts';
	import { getPendingEdit } from '#lib/stores/fileEditor.svelte.ts';
	import { basename } from '#lib/utils/basename.ts';
	import { downloadUrl } from '#lib/utils/download.ts';

	interface Props {
		session: Pick<CodeSessionView, 'root' | 'peer' | 'readFile'>;
		files: NonNullable<CodeSessionView['files']>;
		onclose: () => void;
	}

	let { session, files, onclose }: Props = $props();

	const project = $derived(folderName(session.root));

	let browser = $state<{ load: (path: string | undefined) => Promise<boolean> }>();
	let page = $state<FolderPage | null>(null);
	let error = $state<string | null>(null);

	async function list(path: string | undefined, showHidden: boolean): Promise<FolderPage> {
		const next = await files.list(path ?? '', showHidden);
		const parent = next.path ? next.path.split('/').slice(0, -1).join('/') : null;
		return { ...next, parent };
	}

	/** Open a text file in the read-only viewer, over this. */
	async function show(path: string) {
		const read = session.readFile;
		if (!read) return;
		error = null;
		try {
			const file = await read(path);
			await openRemoteFile(
				{ root: session.root, peer: session.peer, readFile: async () => file },
				path
			);
		} catch (e) {
			console.warn('Session files: not shown', e);
			error = `${basename(path)} can't be shown here. Download it instead.`;
		}
	}

	function download(path: string, folder: boolean) {
		const name = basename(path) || project;
		downloadUrl(files.downloadUrl(path), folder ? `${name}.zip` : name);
	}
</script>

<!-- Escape closes the viewer first, when a file is open over this. -->
<Modal
	open
	title={project}
	labelledBy="session-files-title"
	dismissable={getPendingEdit() === null}
	{onclose}
	maxWidth={620}
>
	<FolderBrowser
		bind:this={browser}
		bind:page
		bind:error
		{list}
		placeholder={project}
		hiddenLabel="Hidden files"
		empty="Nothing here."
		onfile={(path) => void show(path)}
		ondownload={download}
	>
		{#snippet links()}
			<button type="button" class="link" onclick={() => void browser?.load('')}>{project}</button>
		{/snippet}
	</FolderBrowser>
	<div class="button-row">
		<ModalButton disabled={!page} onclick={() => page && download(page.path, true)}>
			{#snippet title()}Download this folder{/snippet}
			{#snippet subtitle()}
				<span
					title="Pick an ignored folder itself, such as node_modules, to download all that is in it."
				>
					A zip, without .git and what Git ignores.
				</span>
			{/snippet}
		</ModalButton>
		<ModalButton variant="subtle" onclick={onclose}>
			{#snippet title()}Close{/snippet}
		</ModalButton>
	</div>
</Modal>

<style>
	.link {
		appearance: none;
		background: none;
		border: none;
		padding: 0;
		color: var(--accent);
		cursor: pointer;
		font: inherit;
	}

	.button-row {
		margin-top: 12px;
	}
</style>
