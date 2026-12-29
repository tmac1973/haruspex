<script lang="ts">
	/**
	 * The folder a new Code session works in, fixed for the session's life:
	 * a new project, made by name in the projects folder (`codeProjectsFolder`),
	 * or an existing folder, by default the last one used (`codeLastRoot`). The
	 * side used last is remembered (`codeNewSessionMode`).
	 *
	 * On Windows the folder is on This PC (`C:\…`, distro `''`) or inside a
	 * WSL2 distro: a distro and a Linux path, typed or browsed (Explorer's
	 * `\\wsl.localhost\<distro>\…` is split into the two by Rust).
	 *
	 * In a git repository the session can work in a new worktree instead, as
	 * a worktree fork does; the choice is remembered (`codeNewWorktree`).
	 */
	import { tick } from 'svelte';
	import Modal from '#lib/components/Modal.svelte';
	import ModeSelector from '#lib/components/ModeSelector.svelte';
	import WorkingDirButton from '#lib/components/WorkingDirButton.svelte';
	import { createCodeProject, wslDistros, type CodeLocation } from '#lib/code/db.ts';
	import {
		browseCodeFolder,
		chooseProjectsFolder,
		projectPath,
		projectsFolder
	} from '#lib/code/projects.ts';
	import { newSession } from '#lib/stores/code.svelte.ts';
	import { getSettings, updateSettings } from '#lib/stores/settings.ts';
	import { errMessage } from '#lib/utils/error.ts';
	import { showToast } from '#lib/stores/toasts.svelte.ts';
	import { gitStatus } from '#lib/code/git.ts';
	import { startRemoteSession } from '#lib/peers/remoteCodeSession.svelte.ts';
	import { peerViews, recentRoots } from '#lib/peers/store.svelte.ts';

	let { open, onclose }: { open: boolean; onclose: () => void } = $props();

	const onWindows = typeof navigator !== 'undefined' && /Windows/i.test(navigator.userAgent);

	let root = $state('');
	/** Windows: the distro `root` is in; `''` is This PC. */
	let distro = $state('');
	let distros = $state<string[]>([]);
	let starting = $state(false);
	let error = $state<string | null>(null);
	let worktree = $state(false);
	type Mode = 'new' | 'existing';
	let mode = $state<Mode>('existing');
	/** New project: its name, and the projects folder it goes in. */
	let name = $state('');
	let parent = $state<CodeLocation | null>(null);
	let nameInput = $state<HTMLInputElement | undefined>();
	/** A project whose session then failed to start: used again, not made twice. */
	let made: { path: string; at: CodeLocation } | null = null;

	const MODES: { value: Mode; title: string; description: string }[] = [
		{
			value: 'new',
			title: 'New project',
			description: 'Makes a folder with a git repository in your projects folder.'
		},
		{
			value: 'existing',
			title: 'Existing folder',
			description: onWindows
				? 'Pick a project folder on this PC or in WSL. The session works in it.'
				: 'Pick the project folder. The session works in it.'
		}
	];

	/** `root` is in a git repository, so it can have a worktree. */
	let inRepo = $state(false);

	/** Other computers a session can start on: connected, and not in lean mode. */
	const peers = $derived(peerViews().filter((p) => p.online && !p.client.lean));
	/** Where it runs: '' for this computer, else another's instance id. */
	let where = $state('');
	const peer = $derived(peers.find((p) => p.id === where) ?? null);
	let peerRoot = $state('');
	let peerWorktree = $state(false);
	/** That computer's WSL distros (Windows); '' is its own folders. */
	let peerDistros = $state<string[]>([]);
	let peerDistro = $state('');

	// A computer picked: its last folder to start from, and its distros.
	$effect(() => {
		const p = peer;
		peerDistros = [];
		peerDistro = '';
		if (!p) return;
		peerRoot = recentRoots(p)[0] ?? '';
		let current = true;
		void p.client
			.op<string[]>({ type: 'wsl.distros' })
			.then((list) => {
				if (current) peerDistros = list ?? [];
			})
			.catch(() => {});
		return () => {
			current = false;
		};
	});

	async function startThere(p: NonNullable<typeof peer>): Promise<void> {
		if (!peerRoot.trim() || starting) return;
		starting = true;
		error = null;
		try {
			await startRemoteSession(p, {
				root: peerRoot,
				worktree: peerWorktree,
				wslDistro: peerDistro || null
			});
			onclose();
		} catch (e) {
			error = errMessage(e);
		} finally {
			starting = false;
		}
	}

	// Each time it opens, start from the last folder used.
	$effect(() => {
		if (open) {
			const s = getSettings();
			root = s.codeLastRoot;
			distro = s.codeLastWslDistro;
			worktree = s.codeNewWorktree;
			mode = savedMode();
			name = '';
			parent = projectsFolder();
			made = null;
			error = null;
			void tick().then(() => nameInput?.focus());
			if (onWindows) void loadDistros();
		}
	});

	// Whether the folder is in a repository; a typed path settles first.
	$effect(() => {
		const folder = root;
		const wsl = onWindows ? distro || null : null;
		inRepo = false;
		if (!open || !folder) return;
		let current = true;
		const timer = setTimeout(() => {
			void gitStatus(folder, wsl)
				.catch(() => null)
				.then((st) => {
					if (current) inRepo = st !== null;
				});
		}, 250);
		return () => {
			current = false;
			clearTimeout(timer);
		};
	});

	const ready = $derived(
		peer ? !!peerRoot.trim() : mode === 'new' ? !!parent && !!name.trim() : !!root
	);
	const startingLabel = $derived.by(() => {
		if (!peer && mode === 'new') return 'Creating the project…';
		return (peer ? peerWorktree : inRepo && worktree) ? 'Creating the worktree…' : 'Starting…';
	});

	async function loadDistros(): Promise<void> {
		const list = await wslDistros();
		distros = list;
		// A distro since removed: back to This PC, without its Linux path.
		if (distro && !list.includes(distro)) {
			distro = '';
			root = '';
		}
	}

	async function browse(): Promise<void> {
		error = null;
		try {
			const loc = await browseCodeFolder(distro ? 'Choose a folder in WSL' : 'Choose a folder', {
				distro
			});
			if (!loc) return;
			distro = loc.wslDistro ?? '';
			root = loc.root;
		} catch (e) {
			error = errMessage(e);
		}
	}

	function savedMode(): Mode {
		return getSettings().codeNewSessionMode === 'new' ? 'new' : 'existing';
	}

	/** The mode to save after a start, when it isn't the saved one. */
	function modeChange(): { codeNewSessionMode?: Mode } {
		return mode === savedMode() ? {} : { codeNewSessionMode: mode };
	}

	async function chooseParent(): Promise<void> {
		error = null;
		try {
			parent = (await chooseProjectsFolder()) ?? parent;
			await tick();
			nameInput?.focus();
		} catch (e) {
			error = errMessage(e);
		}
	}

	async function startNew(): Promise<void> {
		if (!parent || !name.trim() || starting) return;
		starting = true;
		error = null;
		try {
			const path = projectPath(parent, name);
			if (made?.path !== path) {
				const project = await createCodeProject(parent, name);
				made = { path, at: project };
				if (project.notice) showToast(project.notice);
			}
			const { root: at, wslDistro } = made.at;
			const session = await newSession(at, { wslDistro, worktree: false });
			updateSettings({
				codeLastRoot: session.root,
				codeLastWslDistro: session.wslDistro ?? '',
				...modeChange()
			});
			onclose();
		} catch (e) {
			error = errMessage(e);
		} finally {
			starting = false;
		}
	}

	async function start() {
		if (peer) return startThere(peer);
		if (mode === 'new') return startNew();
		if (!root || starting) return;
		starting = true;
		error = null;
		try {
			const inWorktree = inRepo && worktree;
			const session = await newSession(root, {
				wslDistro: onWindows ? distro || null : null,
				worktree: inWorktree
			});
			// The repository's folder, not the new worktree, is offered next time.
			updateSettings({
				codeLastRoot: inWorktree ? root : session.root,
				codeLastWslDistro: session.wslDistro ?? '',
				...(inRepo ? { codeNewWorktree: worktree } : {}),
				...modeChange()
			});
			onclose();
		} catch (e) {
			error = errMessage(e);
		} finally {
			starting = false;
		}
	}
</script>

<Modal {open} maxWidth={460} title="New session" dismissable {onclose}>
	{#if peers.length > 0}
		<label
			class="where"
			title="Another computer runs the session in its own folders, with its own models."
		>
			<span>Where</span>
			<select bind:value={where} aria-label="Where">
				<option value="">This computer</option>
				{#each peers as p (p.id)}
					<option value={p.id}>{p.config.name}</option>
				{/each}
			</select>
		</label>
	{/if}
	{#if peer}
		<div class="folder-row">
			{#if peerDistros.length > 0}
				<select
					aria-label="Location"
					title="Where the folder is on {peer.config.name}"
					bind:value={peerDistro}
				>
					<option value="">Its own folders</option>
					{#each peerDistros as d (d)}
						<option value={d}>{d}</option>
					{/each}
				</select>
			{/if}
			<input
				class="path-input"
				aria-label="Folder on {peer.config.name}"
				placeholder="A folder on {peer.config.name}"
				spellcheck="false"
				list="peer-recent-roots"
				bind:value={peerRoot}
				onkeydown={(e) => {
					if (e.key === 'Enter') void start();
				}}
			/>
			<datalist id="peer-recent-roots">
				{#each recentRoots(peer) as r (r)}
					<option value={r}></option>
				{/each}
			</datalist>
		</div>
		<label
			class="worktree"
			title="In a git repository there: a new folder beside the project on a new branch from the last commit."
		>
			<input type="checkbox" bind:checked={peerWorktree} />
			<span>Work in a new worktree</span>
		</label>
	{:else}
		<div class="mode">
			<ModeSelector
				name="new-session-mode"
				value={mode}
				options={MODES}
				onchange={(m) => {
					mode = m;
					error = null;
				}}
			/>
		</div>
		{#if mode === 'new'}
			{#if parent}
				<input
					class="name-input"
					aria-label="Project name"
					placeholder="my-project"
					spellcheck="false"
					autocomplete="off"
					bind:this={nameInput}
					bind:value={name}
					onkeydown={(e) => {
						if (e.key !== 'Enter') return;
						// Focus goes back to New session as the dialog closes, and the
						// rest of this key press would open it again.
						e.preventDefault();
						void start();
					}}
				/>
				<div class="folder-row parent">
					<code class="path" title={projectPath(parent, name)}>{projectPath(parent, name)}</code>
					{#if parent.wslDistro}
						<span class="distro">{parent.wslDistro}</span>
					{/if}
					<button
						class="btn btn-small"
						title="Change the projects folder (Settings → Code → Projects folder)"
						onclick={() => void chooseParent()}
					>
						Change…
					</button>
				</div>
			{:else}
				<button
					class="btn"
					title="New projects go in it. Change it later in Settings → Code → Projects folder."
					onclick={() => void chooseParent()}
				>
					Choose projects folder…
				</button>
			{/if}
		{:else if onWindows}
			<div class="folder-row">
				<select aria-label="Location" title="Where the folder is" bind:value={distro}>
					<option value="">This PC (Windows)</option>
					{#each distros as d (d)}
						<option value={d}>{d}</option>
					{/each}
				</select>
				<input
					class="path-input"
					aria-label="Folder"
					placeholder={distro ? '~/project' : 'C:\\Users\\you\\project'}
					spellcheck="false"
					bind:value={root}
					onkeydown={(e) => {
						if (e.key === 'Enter') void start();
					}}
				/>
				<button class="btn" onclick={() => void browse()}>Browse…</button>
			</div>
			{#if distro && root.startsWith('/mnt/')}
				<p
					class="note"
					title="Files under /mnt are on Windows; WSL reaches them over a slow bridge."
				>
					Slow: these files are on Windows. Pick This PC instead.
				</p>
			{/if}
		{:else}
			<div class="folder-row">
				<WorkingDirButton
					workingDir={root || null}
					onPick={(dir) => (root = dir)}
					onClear={() => (root = '')}
				/>
				{#if root}
					<code class="path" title={root}>{root}</code>
				{/if}
			</div>
		{/if}
	{/if}
	{#if inRepo && !peer && mode === 'existing'}
		<label
			class="worktree"
			title="A new folder beside the project, <project>-worktrees/<branch>, on a new branch from the last commit. Uncommitted changes and ignored files are not in it."
		>
			<input type="checkbox" bind:checked={worktree} />
			<span>Work in a new worktree</span>
		</label>
	{/if}
	{#if error}
		<!-- Not a <p>: Modal colours those itself. -->
		<div class="error" role="alert">{error}</div>
	{/if}
	<div class="actions">
		<button class="btn" onclick={onclose}>Cancel</button>
		<button class="btn btn-primary" disabled={!ready || starting} onclick={start}>
			{starting ? startingLabel : 'Start session'}
		</button>
	</div>
</Modal>

<style>
	.where {
		display: flex;
		align-items: center;
		gap: 8px;
		margin: 0 0 12px;
		font-size: 0.85rem;
	}

	.mode {
		margin: 0 0 12px;
	}

	.name-input {
		width: 100%;
		box-sizing: border-box;
		padding: 7px 10px;
		border: 1px solid var(--border-strong);
		border-radius: 7px;
		background: var(--bg-input);
		color: var(--text-primary);
		font-size: 0.9rem;
		outline: none;
	}

	.name-input:focus {
		border-color: var(--accent);
	}

	.parent {
		margin-top: 8px;
	}

	.distro {
		font-size: 0.78rem;
		color: var(--text-secondary);
	}

	.folder-row {
		display: flex;
		align-items: center;
		gap: 8px;
		min-width: 0;
	}

	.path {
		flex: 1;
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
		font-size: 0.78rem;
		color: var(--text-secondary);
	}

	.path-input {
		flex: 1;
		min-width: 0;
		font-family: var(--font-mono, monospace);
		font-size: 0.8rem;
	}

	.worktree {
		display: flex;
		align-items: center;
		gap: 8px;
		margin: 12px 0 0;
		font-size: 0.85rem;
	}

	.note {
		margin: 8px 0 0;
		font-size: 0.78rem;
		color: var(--text-secondary);
	}

	.error {
		margin: 10px 0 0;
		font-size: 0.8rem;
		color: var(--error-text);
	}

	.actions {
		display: flex;
		justify-content: flex-end;
		gap: 8px;
		margin-top: 16px;
	}
</style>
