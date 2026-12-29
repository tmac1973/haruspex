<script lang="ts">
	/**
	 * Deploy to, for a project that is there: which app it has already, or
	 * what it takes to give it one. A folder without git is offered a
	 * repository, a `toolchest` remote from an older set-up can be taken over,
	 * and a repository whose main line isn't `main` is asked for its branch.
	 *
	 * `plan` is what to do, once all of it is known; `target` the app it
	 * deploys to already.
	 */
	import DeployFields, {
		type AppOrder,
		type DeployChoice
	} from '#lib/components/code/DeployFields.svelte';
	import type { CodeLocation } from '#lib/code/db.ts';
	import { folderName } from '#lib/code/sessionList.ts';
	import type { DeployFolder } from '#lib/ipc/gen/DeployFolder.ts';
	import { rpc } from '#lib/ipc/rpc.ts';
	import type { ExistingPlan } from '#lib/stores/deploy.svelte.ts';
	import { errMessage } from '#lib/utils/error.ts';

	interface Props {
		at: CodeLocation;
		choice: DeployChoice;
		plan: ExistingPlan | null;
		target: string | null;
		lastTemplate: string;
		fixed: boolean;
		/** Nothing to choose: it is to deploy. */
		only?: boolean;
		onleave: () => void;
		onenter: () => void;
	}

	let {
		at,
		choice = $bindable(),
		plan = $bindable(),
		target = $bindable(),
		lastTemplate,
		fixed,
		only = false,
		onleave,
		onenter
	}: Props = $props();

	/** A typed path settles first. */
	const SETTLE_MS = 250;

	let folder = $state.raw<DeployFolder | null>(null);
	let error = $state<string | null>(null);
	let order = $state<AppOrder | null>(null);
	let picked = $state('');
	/** The user takes the app its remote goes to. */
	let taking = $state(false);
	let creating = $state(false);
	/** Counts the looks asked for, so that one can be asked again. */
	let looks = $state(0);

	const { root, wslDistro } = $derived(at);

	$effect(() => {
		const args = { folder: root, wslDistro };
		void looks;
		folder = null;
		error = null;
		let current = true;
		const timer = setTimeout(() => {
			rpc.deploy_folder(args).then(
				(found) => {
					if (!current) return;
					folder = found;
					taking = false;
					picked = found.branch && found.branches.includes(found.branch) ? found.branch : '';
				},
				(e: unknown) => {
					if (current) error = errMessage(e);
				}
			);
		}, SETTLE_MS);
		return () => {
			current = false;
			clearTimeout(timer);
		};
	});

	/** Its main line isn't `main`, and there is more than one it could be. */
	const askBranch = $derived(
		!!folder && folder.defaultBranch !== 'main' && folder.branches.length > 1
	);
	const branch = $derived.by(() => {
		if (!folder) return '';
		if (askBranch) return picked;
		if (folder.defaultBranch === 'main') return 'main';
		return folder.branches[0] ?? folder.branch ?? 'main';
	});
	const remote = $derived(folder?.remote ?? null);
	const usable = $derived(!!folder?.repository && !remote);

	$effect(() => {
		target = folder?.target?.app ?? null;
	});

	$effect(() => {
		if (!folder || !branch || folder.target) plan = null;
		else if (remote) {
			plan = remote.app && taking ? { kind: 'adopt', app: remote.app, branch } : null;
		} else plan = usable && order ? { kind: 'make', ...order, branch } : null;
	});

	async function createRepository(): Promise<void> {
		creating = true;
		try {
			await rpc.deploy_repository_create({ folder: root, wslDistro });
			looks += 1;
		} catch (e) {
			error = errMessage(e);
		} finally {
			creating = false;
		}
	}
</script>

{#snippet branchRow()}
	{#if askBranch && folder}
		<div class="row">
			<label for="deploy-branch" title="App Toolchest previews this branch.">Branch</label>
			<select id="deploy-branch" bind:value={picked} disabled={fixed}>
				{#if !picked}<option value="">Pick a branch</option>{/if}
				{#each folder.branches as b (b)}
					<option value={b}>{b}</option>
				{/each}
			</select>
		</div>
	{/if}
{/snippet}

{#snippet instead()}
	{#if error}
		<div class="reason" role="alert">{error}</div>
	{:else if !folder}
		<div class="reason" role="status">Looking at the project…</div>
	{:else if !folder.repository}
		<div class="reason">Deploying needs a git repository, and this folder has none.</div>
		<button
			type="button"
			class="btn btn-small create"
			title="Runs git init. Nothing is committed."
			disabled={creating}
			onclick={() => void createRepository()}
		>
			Create a git repository here
		</button>
	{:else if remote?.app}
		<label class="take" title="The remote's address loses its token, and Haruspex gets its own.">
			<input type="checkbox" bind:checked={taking} />
			<span>Use the app {remote.app}, which its remote <code>toolchest</code> goes to</span>
		</label>
		{@render branchRow()}
	{:else}
		<div class="reason" role="alert">
			Its remote <code>toolchest</code> goes somewhere else. Rename that remote first.
		</div>
	{/if}
{/snippet}

{#if folder?.target}
	<div class="has" data-testid="deploy-has-target">
		Deploys to <strong>{folder.target.app}</strong> on App Toolchest.
	</div>
{:else}
	<DeployFields
		project={folderName(root)}
		bind:choice
		bind:order
		{lastTemplate}
		{fixed}
		{only}
		{onleave}
		{onenter}
		existing
		instead={usable ? undefined : instead}
		more={branchRow}
	/>
{/if}

<style>
	.has {
		margin-top: 14px;
		font-size: 0.85rem;
	}

	.reason {
		margin-top: 8px;
		font-size: 0.78rem;
		color: var(--text-secondary);
	}

	.create {
		margin-top: 8px;
	}

	.take {
		display: flex;
		align-items: baseline;
		gap: 8px;
		margin-top: 10px;
		overflow-wrap: anywhere;
	}

	.row {
		display: flex;
		align-items: center;
		gap: 8px;
		margin-top: 10px;
	}

	.row label {
		flex: 0 0 5.5em;
	}

	.row select {
		flex: 1;
		min-width: 0;
		padding: 6px 10px;
		border: 1px solid var(--border-strong);
		border-radius: 7px;
		background: var(--bg-input);
		color: var(--text-primary);
		font-size: 0.85rem;
	}
</style>
