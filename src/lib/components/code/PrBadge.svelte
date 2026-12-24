<script lang="ts">
	/**
	 * The session's pull request in its header (#1391): `#123` with a dot for
	 * its checks, or **Link PR…** when none is bound. The menu opens it on
	 * GitHub, switches GitHub's auto-merge and Auto-fix, lists failing checks
	 * and what Auto-fix left waiting, and unlinks it.
	 *
	 * The row comes from the watcher in Rust; window focus asks it to look
	 * again.
	 */
	import { onMount, tick } from 'svelte';
	import {
		autoFixBlocked,
		autoMergeBlocked,
		autoMergeOn,
		badgeState,
		badgeTitle,
		failingChecks,
		isOpen,
		waitingItems,
		type SessionPr
	} from '#lib/code/pr.svelte.ts';
	import { openInBrowser } from '#lib/utils/openInBrowser.ts';
	import { showToast } from '#lib/stores/toasts.svelte.ts';
	import { errMessage } from '#lib/utils/error.ts';

	let { pr }: { pr: SessionPr } = $props();

	const row = $derived(pr.row);
	const dot = $derived(row ? badgeState(row) : null);
	const failing = $derived(row ? failingChecks(row) : []);
	const merging = $derived(row ? autoMergeOn(row) : false);
	const mergeBlocked = $derived(row ? autoMergeBlocked(row) : null);
	const queue = $derived(!!row?.snapshot?.merge_queue_base);
	const fixing = $derived(!!row?.auto_fix);
	const fixBlocked = $derived(row ? autoFixBlocked(row) : null);
	const waiting = $derived(row ? waitingItems(row) : []);

	let open = $state(false);
	let url = $state('');
	let linkError = $state<string | null>(null);
	let working = $state(false);
	let root = $state<HTMLDivElement | null>(null);
	let input = $state<HTMLInputElement | null>(null);

	onMount(() => {
		const onFocus = () => {
			if (isOpen(pr.row)) void pr.pollNow().catch(() => {});
		};
		window.addEventListener('focus', onFocus);
		return () => window.removeEventListener('focus', onFocus);
	});

	async function toggle() {
		open = !open;
		linkError = null;
		if (open && !row) {
			url = '';
			await tick();
			input?.focus();
		}
	}

	async function link() {
		if (!url.trim() || working) return;
		working = true;
		linkError = null;
		try {
			await pr.link(url);
			open = false;
		} catch (e) {
			linkError = errMessage(e);
		} finally {
			working = false;
		}
	}

	async function toggleAutoMerge() {
		if (mergeBlocked || working) return;
		working = true;
		try {
			await pr.setAutoMerge(!merging);
		} catch (e) {
			showToast(`Couldn't change auto-merge: ${errMessage(e)}`, { kind: 'error' });
		} finally {
			working = false;
		}
	}

	async function toggleAutoFix() {
		if (working || (!fixing && fixBlocked)) return;
		working = true;
		try {
			await pr.setAutoFix(!fixing);
		} catch (e) {
			showToast(`Couldn't change Auto-fix: ${errMessage(e)}`, { kind: 'error' });
		} finally {
			working = false;
		}
	}

	async function unlink() {
		open = false;
		try {
			await pr.unlink();
		} catch (e) {
			showToast(`Couldn't unlink the PR: ${errMessage(e)}`, { kind: 'error' });
		}
	}

	function visit(target: string | null | undefined) {
		open = false;
		if (target) void openInBrowser(target);
	}

	function onWindowClick(e: MouseEvent) {
		if (open && root && !e.composedPath().includes(root)) open = false;
	}

	function onKey(e: KeyboardEvent) {
		if (open && e.key === 'Escape') open = false;
	}
</script>

<svelte:window onclick={onWindowClick} onkeydown={onKey} />

<div class="pr-control" bind:this={root}>
	{#if row && dot}
		<button
			class="pr"
			class:closed={dot === 'closed'}
			data-testid="pr-badge"
			data-state={dot}
			title={badgeTitle(row, pr.error)}
			aria-haspopup="menu"
			aria-expanded={open}
			onclick={toggle}
		>
			<span class="dot {dot}" class:stale={!!pr.error} aria-hidden="true"></span>
			<span class="num">#{row.number}</span>
			{#if merging && isOpen(row)}
				<span class="auto" data-testid="pr-auto-merge-mark" aria-label="auto-merge on">⇣</span>
			{/if}
		</button>
	{:else}
		<button
			class="pr link"
			data-testid="pr-link"
			title="Watch a pull request's checks from this session."
			aria-haspopup="menu"
			aria-expanded={open}
			onclick={toggle}
		>
			Link PR…
		</button>
	{/if}

	{#if open}
		<div class="menu" role="menu" data-testid="pr-menu">
			{#if row}
				<button role="menuitem" onclick={() => visit(row.url)}>Open on GitHub</button>
				{#if isOpen(row)}
					<button
						role="menuitemcheckbox"
						class="switch"
						aria-checked={merging}
						disabled={!!mergeBlocked || working}
						title={mergeBlocked ??
							(queue
								? 'Add this PR to its base branch’s merge queue.'
								: 'GitHub merges this PR once its required checks pass.')}
						onclick={toggleAutoMerge}
					>
						<span class="tick" aria-hidden="true">{merging ? '✓' : ''}</span>{queue
							? 'Merge queue'
							: 'Auto-merge'}
					</button>
					<button
						role="menuitemcheckbox"
						class="switch"
						data-testid="pr-auto-fix"
						aria-checked={fixing}
						disabled={(!fixing && !!fixBlocked) || working}
						title={(!fixing && fixBlocked) ||
							'Wakes this session to fix failed checks, conflicts and comments.'}
						onclick={toggleAutoFix}
					>
						<span class="tick" aria-hidden="true">{fixing ? '✓' : ''}</span>Auto-fix
					</button>
				{/if}
				{#if failing.length > 0}
					<div class="sep"></div>
					<p class="label">Failing</p>
					<!-- By position: two workflows may each have a check of this name. -->
					{#each failing as check, i (i)}
						<button
							role="menuitem"
							class="check"
							title={check.url ?? check.name}
							disabled={!check.url}
							onclick={() => visit(check.url)}
						>
							{check.name}
						</button>
					{/each}
				{/if}
				{#if waiting.length > 0}
					<div class="sep"></div>
					<p class="label" title="Auto-fix gave up on these. Turn it on again to retry.">Waiting</p>
					{#each waiting as item, i (i)}
						<button
							role="menuitem"
							title={item.url ?? item.label}
							disabled={!item.url}
							onclick={() => visit(item.url)}
						>
							{item.label}
						</button>
					{/each}
				{/if}
				<div class="sep"></div>
				<button role="menuitem" onclick={unlink}>Unlink</button>
			{:else}
				<form
					class="link-form"
					onsubmit={(e) => {
						e.preventDefault();
						void link();
					}}
				>
					<input
						bind:this={input}
						bind:value={url}
						placeholder="https://github.com/owner/repo/pull/123"
						aria-label="Pull request link"
					/>
					<button type="submit" disabled={!url.trim() || working}>Link</button>
				</form>
				{#if linkError}
					<p class="error" role="alert">{linkError}</p>
				{/if}
			{/if}
		</div>
	{/if}
</div>

<style>
	.pr-control {
		position: relative;
	}

	.pr {
		display: inline-flex;
		align-items: center;
		gap: 5px;
		padding: 2px 7px;
		font-size: 0.72rem;
		font-weight: 600;
		border: 1px solid var(--border-strong);
		border-radius: 999px;
		background: none;
		color: var(--text-secondary);
		cursor: pointer;
	}

	.pr:hover {
		background: var(--bg-secondary);
		color: var(--text-primary);
	}

	.pr.link {
		border-style: dashed;
		font-weight: 500;
	}

	.auto {
		font-size: 0.7rem;
		color: #8250df;
	}

	.pr.closed .num {
		text-decoration: line-through;
	}

	.dot {
		width: 7px;
		height: 7px;
		border-radius: 50%;
		background: var(--text-secondary);
	}

	.dot.passed {
		background: var(--success, #2da44e);
	}

	.dot.failed {
		background: var(--error-text, #d73a49);
	}

	.dot.conflict {
		background: var(--warning, #d9a400);
	}

	.dot.merged {
		background: #8250df;
	}

	.dot.stale {
		opacity: 0.45;
	}

	.menu {
		position: absolute;
		top: calc(100% + 4px);
		left: 0;
		z-index: 30;
		min-width: 220px;
		max-width: 340px;
		padding: 4px;
		border: 1px solid var(--border-strong);
		border-radius: 8px;
		background: var(--bg-primary);
		box-shadow: 0 8px 24px rgba(0, 0, 0, 0.25);
	}

	.menu button[role='menuitem'],
	.menu button[role='menuitemcheckbox'] {
		display: block;
		width: 100%;
		padding: 5px 8px;
		border: none;
		border-radius: 5px;
		background: none;
		color: var(--text-primary);
		font-size: 0.78rem;
		text-align: left;
		cursor: pointer;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.menu button[role='menuitem']:hover:not(:disabled),
	.menu button[role='menuitemcheckbox']:hover:not(:disabled) {
		background: var(--bg-secondary);
	}

	.menu button:disabled {
		cursor: default;
		opacity: 0.6;
	}

	.check {
		font-family: var(--font-mono, monospace);
	}

	.tick {
		display: inline-block;
		width: 16px;
		color: var(--accent);
	}

	.label {
		margin: 4px 8px 2px;
		font-size: 0.7rem;
		color: var(--text-secondary);
	}

	.sep {
		height: 1px;
		margin: 4px 0;
		background: var(--border);
	}

	.link-form {
		display: flex;
		gap: 6px;
		padding: 4px;
	}

	.link-form input {
		flex: 1;
		min-width: 240px;
		padding: 3px 6px;
		font-size: 0.78rem;
		border: 1px solid var(--border-strong);
		border-radius: 5px;
		background: var(--bg-input);
		color: var(--text-primary);
	}

	.link-form button {
		padding: 3px 8px;
		font-size: 0.76rem;
		border: 1px solid var(--border-strong);
		border-radius: 5px;
		background: var(--bg-secondary);
		color: var(--text-primary);
		cursor: pointer;
	}

	.error {
		margin: 2px 8px 6px;
		font-size: 0.74rem;
		color: var(--error-text, #d73a49);
	}
</style>
