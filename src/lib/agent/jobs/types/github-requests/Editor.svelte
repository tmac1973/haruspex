<script lang="ts">
	// GitHub requests' section of the job editor (see JobTypeEditorProps),
	// also the body of Home's Add card form for GitHub requests.
	import { invoke } from '@tauri-apps/api/core';
	import type { SandboxProbe } from '#lib/ipc/gen/SandboxProbe.ts';
	import { rpc } from '#lib/ipc/rpc.ts';
	import Tooltip from '#lib/components/Tooltip.svelte';
	import { serverNotice } from '#lib/home/github.ts';
	import RepoRows from '#lib/agent/jobs/types/github-requests/RepoRows.svelte';
	import { SUPPORTED_VERBS } from '#lib/agent/jobs/types/github-requests/verbs.ts';
	import {
		DEFAULT_DAILY_LIMIT,
		MAX_DAILY_LIMIT,
		type GitHubRequestsConfig
	} from '#lib/agent/jobs/types/github-requests/config.ts';

	let { config = $bindable() }: { config: Record<string, unknown> } = $props();

	const cfg = config as unknown as GitHubRequestsConfig;
	const notice = serverNotice();
	const verbs = SUPPORTED_VERBS.map((v) => `/haruspex ${v}`).join(' or ');

	/** Why `/haruspex fix` can't run here, once asked; null while it can. */
	let noFix = $state<string | null>(null);
	/** Windows: folders the fix's sandbox needs and can't reach. */
	let blocked = $state<string[]>([]);
	let granting = $state(false);
	let grantError = $state<string | null>(null);
	function show(p: SandboxProbe | null) {
		if (p && !p.available) noFix = p.reason ?? 'no reason given';
		blocked = p?.blocked ?? [];
	}
	$effect(() => {
		void invoke<SandboxProbe | null>('command_sandbox_probe')
			.then(show)
			.catch(() => {});
	});
	async function grant() {
		granting = true;
		grantError = null;
		try {
			show(await rpc.command_sandbox_grant_toolchains());
		} catch (e) {
			grantError = String(e);
		} finally {
			granting = false;
		}
	}

	let unlimited = $state(cfg.dailyLimit === null);
	let limit = $state(cfg.dailyLimit ?? DEFAULT_DAILY_LIMIT);
	$effect(() => {
		cfg.dailyLimit = unlimited ? null : limit;
	});
</script>

<p class="lead">Comment <code>{verbs}</code> on an issue to start.</p>
{#if notice}
	<p class="warning">{notice}</p>
{/if}
{#if noFix}
	<p class="warning" title={noFix}>Fix needs a network sandbox, and this computer has none.</p>
{:else if blocked.length > 0}
	<p class="warning" title={blocked.join('\n')}>
		Fix's sandbox can't reach {blocked.length === 1
			? 'a folder it needs'
			: `${blocked.length} folders it needs`}.
		<button
			type="button"
			class="grant"
			onclick={grant}
			disabled={granting}
			title="Windows asks for an administrator. Toolchain folders become readable to the sandbox; C:\\ and C:\\Users only show it their own attributes."
		>
			{granting ? 'Waiting for Windows…' : 'Let it read them'}
		</button>
	</p>
	{#if grantError}
		<p class="warning">{grantError}</p>
	{/if}
{/if}

<div class="field">
	<span class="label">
		Repositories
		<Tooltip
			label="About the repositories"
			text="Only comments you write, on open issues in these repositories, are acted on. Each needs your local checkout; requests work in a fresh worktree of it."
		/>
	</span>
	<RepoRows bind:repos={cfg.repos} />
</div>

<div class="field">
	<span class="label">
		Daily limit
		<Tooltip
			label="About the daily limit"
			text="The most requests acted on each day, counted from midnight. Requests over it are ignored."
		/>
	</span>
	<div class="limit">
		<input
			type="number"
			min="1"
			max={MAX_DAILY_LIMIT}
			bind:value={limit}
			disabled={unlimited}
			aria-label="Requests a day"
		/>
		<label class="check">
			<input type="checkbox" bind:checked={unlimited} />
			No limit
		</label>
	</div>
</div>

<style>
	.lead {
		font-size: 0.88rem;
		margin: 0;
	}

	.label {
		display: inline-flex;
		align-items: center;
		gap: 2px;
		font-size: 0.82rem;
		color: var(--text-secondary);
	}

	.warning {
		font-size: 0.8rem;
		color: var(--warning, var(--text-secondary));
	}
	.grant {
		margin-left: 0.4rem;
		font-size: 0.78rem;
	}

	.limit {
		display: flex;
		align-items: center;
		gap: 12px;
	}

	.limit input[type='number'] {
		width: 6rem;
	}

	.check {
		display: flex;
		align-items: center;
		gap: 6px;
		font-size: 0.88rem;
	}
</style>
