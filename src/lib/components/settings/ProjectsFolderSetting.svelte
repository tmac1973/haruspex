<script lang="ts">
	/**
	 * Settings → Code → Projects folder: where New project in the New session
	 * dialog makes its folders. Each user's own. On Windows it is on this PC or
	 * in a WSL distro, as a session's folder is.
	 */
	import { onMount } from 'svelte';
	import { resolveCodeFolder, wslDistros } from '#lib/code/db.ts';
	import { browseCodeFolder, projectsFolder, saveProjectsFolder } from '#lib/code/projects.ts';
	import { isTauriRuntime } from '#lib/ipc/transport.ts';
	import { errMessage } from '#lib/utils/error.ts';

	const onWindows = typeof navigator !== 'undefined' && /Windows/i.test(navigator.userAgent);
	const saved = projectsFolder();

	let root = $state(saved?.root ?? '');
	let distro = $state(saved?.wslDistro ?? '');
	let distros = $state<string[]>([]);
	let error = $state<string | null>(null);

	onMount(async () => {
		if (onWindows) distros = await wslDistros();
	});

	async function browse(): Promise<void> {
		error = null;
		try {
			const picked = await browseCodeFolder('Choose your projects folder', {
				distro,
				start: root || undefined
			});
			if (!picked) return;
			await saveProjectsFolder(picked);
			root = picked.root;
			distro = picked.wslDistro ?? '';
		} catch (e) {
			error = errMessage(e);
		}
	}

	/** Windows: the typed folder, or another location for it. */
	async function commit(): Promise<void> {
		error = null;
		try {
			if (!root.trim()) return await saveProjectsFolder(null);
			const typed = isTauriRuntime()
				? await resolveCodeFolder(root, distro || null)
				: { root: root.trim(), wslDistro: null };
			await saveProjectsFolder(typed);
			root = typed.root;
			distro = typed.wslDistro ?? '';
		} catch (e) {
			error = errMessage(e);
		}
	}

	async function clear(): Promise<void> {
		root = '';
		distro = '';
		await commit();
	}
</script>

<section class="settings-section" id="projects-folder">
	<h2>Projects folder</h2>
	<div class="row">
		{#if onWindows}
			<select
				aria-label="Projects folder location"
				title="Where the folder is"
				bind:value={distro}
				onchange={() => root && void commit()}
			>
				<option value="">This PC (Windows)</option>
				{#each distros as d (d)}
					<option value={d}>{d}</option>
				{/each}
			</select>
			<input
				type="text"
				aria-label="Projects folder"
				placeholder={distro ? '~/projects' : 'C:\\Users\\you\\projects'}
				spellcheck="false"
				bind:value={root}
				onchange={() => void commit()}
			/>
			<button class="btn btn-small" onclick={() => void browse()}>Browse…</button>
		{:else if root}
			<code title={root}>{root}</code>
			<button class="btn btn-small" onclick={() => void browse()}>Change…</button>
			<button class="btn btn-small" onclick={() => void clear()}>Clear</button>
		{:else}
			<span class="none">None</span>
			<button class="btn btn-small" onclick={() => void browse()}>Choose folder…</button>
		{/if}
	</div>
	{#if error}
		<p class="error" role="alert">{error}</p>
	{/if}
	<p class="help">Where New session → New project makes its folders.</p>
</section>

<style>
	.row {
		display: flex;
		align-items: center;
		gap: 8px;
		min-width: 0;
		font-size: 0.9rem;
	}

	code {
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	input {
		flex: 1;
		min-width: 0;
		padding: 6px 8px;
		border: 1px solid var(--border-strong);
		border-radius: 7px;
		background: var(--bg-input);
		color: var(--text-primary);
		font-family: var(--font-mono, monospace);
		font-size: 0.85rem;
	}

	.none,
	.help {
		color: var(--text-secondary);
	}

	.help {
		margin: 8px 0 0;
		font-size: 0.85rem;
	}

	.error {
		margin: 8px 0 0;
		font-size: 0.85rem;
		color: var(--error-text);
	}
</style>
