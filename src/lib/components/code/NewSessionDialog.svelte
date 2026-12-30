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
	 * A new project can be an app on the user's App Toolchest (`DeployFields`):
	 * the app is made first, and its starter code is the project. An existing
	 * folder can get an app too (`DeployExisting`), before its session starts.
	 *
	 * In a git repository the session can work in a new worktree instead, as
	 * a worktree fork does; the choice is remembered (`codeNewWorktree`).
	 */
	import { tick, untrack } from 'svelte';
	import Modal from '#lib/components/Modal.svelte';
	import ModeSelector from '#lib/components/ModeSelector.svelte';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
	import DeployFields, {
		type AppOrder,
		type DeployChoice
	} from '#lib/components/code/DeployFields.svelte';
	import DeployExisting from '#lib/components/code/DeployExisting.svelte';
	import DeployProgress from '#lib/components/code/DeployProgress.svelte';
	import WorkingDirButton from '#lib/components/WorkingDirButton.svelte';
	import { createCodeProject, wslDistros, type CodeLocation } from '#lib/code/db.ts';
	import {
		browseCodeFolder,
		chooseProjectsFolder,
		projectPath,
		projectsFolder
	} from '#lib/code/projects.ts';
	import { deployOffered, mayDeploy as mayDeployNow } from '#lib/stores/appToolchest.svelte.ts';
	import {
		appStays,
		connectProject,
		deployIsFixed,
		deployProject,
		deployRun,
		deployUnderWay,
		FIRST_PUSH_MESSAGE,
		leaveDeploy,
		stopDeploy,
		stopLeaves,
		type ExistingPlan
	} from '#lib/stores/deploy.svelte.ts';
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
	let made = $state<{ path: string; at: CodeLocation } | null>(null);

	/** New project: where it deploys, and the app to make. */
	let deployTo = $state<DeployChoice>('nowhere');
	let appOrder = $state<AppOrder | null>(null);
	/** An admin may change it while the dialog is open. */
	const mayDeploy = $derived(mayDeployNow());
	const deploying = $derived(mayDeploy && mode === 'new' && deployTo !== 'nowhere');
	/** The app picked to open, whose name the project got. */
	let namedAfter = '';
	/** Existing folder: the same, asked anew each time. */
	let joinTo = $state<DeployChoice>('nowhere');
	let joinPlan = $state<ExistingPlan | null>(null);
	/** The app the folder has already. */
	let joined = $state<string | null>(null);
	/** Connected, though its session then failed to start: not done twice. */
	let connected = $state<{ at: string; plan: ExistingPlan } | null>(null);
	const folder = $derived<CodeLocation>({ root, wslDistro: onWindows ? distro || null : null });
	const isConnected = $derived(connected?.at === folderKey(folder));
	const joining = $derived(
		mayDeploy && mode === 'existing' && joinTo === 'app_toolchest' && !joined && !isConnected
	);
	const run = $derived(deployRun());
	const underWay = $derived(deployUnderWay());
	/** The app is made and its project isn't: only the same can go on. */
	const fixed = $derived(deployIsFixed());
	/** Closed while the app is being made: whether to stop is asked. */
	let asking = $state(false);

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
			close();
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
			asking = false;
			// Remembered only while there is one to deploy to.
			joinTo = 'nowhere';
			connected = null;
			namedAfter = '';
			deployTo = untrack(deployOffered) ? s.codeLastDeploy : 'nowhere';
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

	/** Its project is made; only the session failed to start. */
	const isMade = $derived(!!parent && made?.path === projectPath(parent, name));
	const ready = $derived(
		peer
			? !!peerRoot.trim()
			: mode === 'new'
				? !!parent && !!name.trim() && (!deploying || !!appOrder || isMade)
				: !!root && (!joining || !!joinPlan)
	);
	const startingLabel = $derived.by(() => {
		if (!peer && mode === 'new') return isMade ? 'Starting…' : 'Creating the project…';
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
		if (!parent || !name.trim() || starting || underWay) return;
		error = null;
		const path = projectPath(parent, name);
		if (deploying && !isMade) {
			// `run` says how it goes, and why there is no project.
			const at = await makeApp(parent);
			if (!at) return;
			made = { path, at };
		}
		starting = true;
		try {
			if (made?.path !== path) made = { path, at: await makeFolder(parent) };
			const { root: at, wslDistro } = made.at;
			const session = await newSession(at, { wslDistro, worktree: false });
			updateSettings({
				codeLastRoot: session.root,
				codeLastWslDistro: session.wslDistro ?? '',
				...modeChange(),
				...deployChange()
			});
			close();
		} catch (e) {
			error = errMessage(e);
		} finally {
			starting = false;
		}
	}

	/** A project without a name of its own is called as the app it opens. */
	function nameAfter(app: string): void {
		if (name.trim() && name !== namedAfter) return;
		name = namedAfter = app;
	}

	async function makeFolder(into: CodeLocation): Promise<CodeLocation> {
		const project = await createCodeProject(into, name);
		if (project.notice) showToast(project.notice);
		return project;
	}

	/** The app and its project; null when that failed or was stopped, as `run` says. */
	async function makeApp(into: CodeLocation): Promise<CodeLocation | null> {
		if (!appOrder) return null;
		return deployProject({
			...appOrder,
			folder: into.root,
			wslDistro: into.wslDistro,
			name: name.trim()
		});
	}

	/** Where new projects deploy, to save after a start, when it changed. */
	function deployChange(): {
		codeLastDeploy?: Exclude<DeployChoice, 'open_app'>;
		codeLastTemplate?: string;
	} {
		// Opening an app is for once: the next project starts as before.
		if (!mayDeploy || deployTo === 'open_app') return {};
		const s = getSettings();
		const template = deploying ? appOrder?.template : undefined;
		return {
			...(deployTo === (s.codeLastDeploy ?? 'nowhere') ? {} : { codeLastDeploy: deployTo }),
			...(template && template !== s.codeLastTemplate ? { codeLastTemplate: template } : {})
		};
	}

	function close(): void {
		if (underWay) {
			asking = true;
			return;
		}
		// What a failed one left half-made goes.
		void leaveDeploy();
		onclose();
	}

	function stopAndClose(): void {
		asking = false;
		void leaveDeploy();
		onclose();
	}

	function folderKey(at: CodeLocation): string {
		return `${at.wslDistro ?? ''}:${at.root}`;
	}

	/** Give the folder's project its app; false when that failed, as `run` says. */
	async function connectFolder(): Promise<boolean> {
		const plan = joinPlan;
		if (!plan || !(await connectProject(plan, folder))) return false;
		connected = { at: folderKey(folder), plan };
		return true;
	}

	async function start() {
		if (peer) return startThere(peer);
		if (mode === 'new') return startNew();
		if (!root || starting || underWay) return;
		starting = true;
		error = null;
		try {
			if (joining && !(await connectFolder())) return;
			const inWorktree = inRepo && worktree;
			const session = await newSession(root, {
				wslDistro: onWindows ? distro || null : null,
				worktree: inWorktree
			});
			if (isConnected && connected?.plan.kind === 'make') session.addToDraft(FIRST_PUSH_MESSAGE);
			// The repository's folder, not the new worktree, is offered next time.
			updateSettings({
				codeLastRoot: inWorktree ? root : session.root,
				codeLastWslDistro: session.wslDistro ?? '',
				...(inRepo ? { codeNewWorktree: worktree } : {}),
				...modeChange()
			});
			close();
		} catch (e) {
			error = errMessage(e);
		} finally {
			starting = false;
		}
	}
</script>

<Modal
	{open}
	maxWidth={460}
	title="New session"
	labelledBy="new-session-title"
	dismissable
	onclose={close}
>
	<!-- One size whatever is picked, so that the dialog doesn't jump. -->
	<div class="content" class:with-deploy={mayDeploy} class:with-where={peers.length > 0}>
		{#if underWay && run}
			<DeployProgress {run} />
		{/if}
		<!-- Hidden, not gone, while an app is made: a retry needs what it holds. -->
		<div hidden={underWay}>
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
							disabled={fixed}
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
							<code class="path" title={projectPath(parent, name)}>
								{projectPath(parent, name)}
							</code>
							{#if parent.wslDistro}
								<span class="distro">{parent.wslDistro}</span>
							{/if}
							<button
								class="btn btn-small"
								disabled={fixed}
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
			{#if mode === 'new' && !peer && mayDeploy && parent}
				<DeployFields
					project={name}
					bind:choice={deployTo}
					bind:order={appOrder}
					onpick={nameAfter}
					lastTemplate={getSettings().codeLastTemplate ?? ''}
					{fixed}
					onleave={close}
					onenter={() => void start()}
				/>
			{/if}
			{#if mode === 'existing' && !peer && mayDeploy && root}
				<DeployExisting
					at={folder}
					bind:choice={joinTo}
					bind:plan={joinPlan}
					bind:target={joined}
					lastTemplate={getSettings().codeLastTemplate ?? ''}
					{fixed}
					onleave={close}
					onenter={() => void start()}
				/>
			{/if}
			{#if run && (deploying || joining)}
				<div class="error" role="alert">
					{run.error ?? 'Stopped.'}
					{#if run.appMade && !run.order.open}
						{appStays(run.order.app)}
					{/if}
				</div>
			{/if}
		</div>
		{#if error}
			<!-- Not a <p>: Modal colours those itself. -->
			<div class="error" role="alert">{error}</div>
		{/if}
	</div>
	<div class="actions">
		{#if underWay}
			<button class="btn" disabled={run?.state === 'stopping'} onclick={() => void stopDeploy()}>
				{run?.state === 'stopping' ? 'Stopping…' : 'Cancel'}
			</button>
		{:else}
			<button class="btn" onclick={close}>Cancel</button>
			<button class="btn btn-primary" disabled={!ready || starting} onclick={start}>
				{starting ? startingLabel : run && (deploying || joining) ? 'Retry' : 'Start session'}
			</button>
		{/if}
	</div>
</Modal>

<ConfirmDialog
	open={open && asking && underWay}
	title="Stop {run?.order.open ? 'opening' : 'creating'} {run?.order.app}?"
	message={stopLeaves(run)}
	confirmLabel="Stop"
	cancelLabel="Keep going"
	onconfirm={stopAndClose}
	oncancel={() => (asking = false)}
/>

<style>
	.content {
		/* Fits New project with an error line; with-deploy, also App Toolchest's
		   fields, a two-line description and a two-line error. */
		--fits: 12.5rem;
		height: var(--fits);
		/* Room for focus rings, which scrolling would cut. */
		margin: 0 -4px;
		padding: 0 4px;
		overflow-y: auto;
	}

	.content.with-deploy {
		--fits: 25.75rem;
	}

	.content.with-where {
		height: calc(var(--fits) + 2.75rem);
	}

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
