<script lang="ts">
	// The repos a GitHub requests job watches, each with the user's checkout
	// of it. Used by the job editor and Home's Add card form.
	import { invoke } from '@tauri-apps/api/core';
	import WorkingDirButton from '#lib/components/WorkingDirButton.svelte';
	import { checkoutOf } from '#lib/code/checkoutOf.ts';
	import { badRepo } from '#lib/home/github.ts';
	import { MAX_REPOS, type RepoCheckout } from '#lib/agent/jobs/types/github-requests/config.ts';

	let { repos = $bindable() }: { repos: RepoCheckout[] } = $props();

	/** Row index → why its checkout won't do, from git; absent when it will. */
	let wrong = $state<Record<number, string>>({});

	function shaped(repo: string): boolean {
		return repo.trim() !== '' && badRepo([repo.trim()]) === null;
	}

	/** Fill an empty checkout from the newest Code session in a clone of the repo. */
	async function prefill(i: number): Promise<void> {
		const row = repos[i];
		if (!row || row.checkout || !shaped(row.repo)) return;
		const found = await checkoutOf(row.repo.trim()).catch(() => null);
		if (found && repos[i] === row && !row.checkout) row.checkout = found;
	}

	async function verify(i: number, repo: string, checkout: string): Promise<void> {
		let why: string | null = null;
		try {
			const found = await invoke<string | null>('code_checkout_find', {
				repo,
				roots: [checkout]
			});
			if (!found) why = `Not a checkout of ${repo}: its origin is another repository.`;
		} catch {
			why = null;
		}
		const row = repos[i];
		if (row?.repo.trim() !== repo || row.checkout !== checkout) return;
		const next = { ...wrong };
		if (why) next[i] = why;
		else delete next[i];
		wrong = next;
	}

	$effect(() => {
		wrong = {};
		repos.forEach((r, i) => {
			if (shaped(r.repo) && r.checkout) void verify(i, r.repo.trim(), r.checkout);
		});
	});

	function add(): void {
		repos = [...repos, { repo: '', checkout: '' }];
	}

	function remove(i: number): void {
		repos = repos.filter((_, j) => j !== i);
		if (repos.length === 0) repos = [{ repo: '', checkout: '' }];
	}
</script>

<div class="rows">
	{#each repos as row, i (i)}
		<div class="row">
			<input
				type="text"
				bind:value={row.repo}
				onblur={() => void prefill(i)}
				placeholder="owner/name"
				aria-label="Repository"
				spellcheck="false"
			/>
			<WorkingDirButton
				workingDir={row.checkout || null}
				onPick={(dir) => (row.checkout = dir)}
				onClear={() => (row.checkout = '')}
				emptyTitle="Choose your local checkout of this repository"
			/>
			<button type="button" class="remove" onclick={() => remove(i)} title="Remove this repository">
				×
			</button>
		</div>
		{#if wrong[i]}
			<span class="warning">{wrong[i]}</span>
		{/if}
	{/each}
	{#if repos.length < MAX_REPOS}
		<button type="button" class="add" onclick={add}>Add repository</button>
	{/if}
</div>

<style>
	.rows {
		display: flex;
		flex-direction: column;
		gap: 6px;
	}

	.row {
		display: flex;
		align-items: center;
		gap: 8px;
	}

	.row input {
		flex: 1;
		min-width: 0;
	}

	.remove {
		background: none;
		border: none;
		color: var(--text-secondary);
		cursor: pointer;
		font-size: 1rem;
	}

	.add {
		align-self: flex-start;
	}

	.warning {
		font-size: 0.8rem;
		color: var(--warning, var(--text-secondary));
	}
</style>
