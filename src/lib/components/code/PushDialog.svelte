<script lang="ts">
	/**
	 * Committing the project's changes and pushing them to the preview: which
	 * files go, the message, then how it went. Rust does it (services'
	 * `app_toolchest::upload`), and closing this stops nothing.
	 */
	import { onMount } from 'svelte';
	import Modal from '#lib/components/Modal.svelte';
	import { shortCommit, type SessionDeploy } from '#lib/code/sessionDeploy.svelte.ts';
	import type { DeployChanges } from '#lib/ipc/gen/DeployChanges.ts';
	import type { DeployState } from '#lib/ipc/gen/DeployState.ts';
	import { rpc } from '#lib/ipc/rpc.ts';
	import { errMessage } from '#lib/utils/error.ts';
	import { openInBrowser } from '#lib/utils/openInBrowser.ts';

	let {
		deploy,
		session,
		app,
		onclose,
		onfix
	}: {
		deploy: SessionDeploy;
		session: string;
		app: DeployState;
		onclose: () => void;
		/** Hand the failure to the agent. */
		onfix: () => void;
	} = $props();

	let changes = $state.raw<DeployChanges | null>(null);
	let unread = $state<string | null>(null);
	/** Paths the user left out. */
	let left = $state<Record<string, boolean>>({});
	let message = $state('');

	const run = $derived(deploy.pushing);
	const files = $derived(changes?.files ?? []);
	const picked = $derived(files.filter((f) => !f.refused && !left[f.path]).map((f) => f.path));
	/** Commits that are there already go along. */
	const waiting = $derived(app.unpushed !== 0);
	const ready = $derived(
		!!changes && !changes.blocked && (picked.length > 0 ? !!message.trim() : waiting)
	);
	const commits = $derived(app.unpushed === 1 ? '1 commit' : `${app.unpushed} commits`);

	function push() {
		if (!ready) return;
		// None named: whatever changes meanwhile goes along.
		const all = picked.length === files.length;
		void deploy.push({ message: message.trim(), files: all ? undefined : picked });
	}

	/** A log's end says what failed. */
	function toEnd(log: HTMLElement) {
		log.scrollTop = log.scrollHeight;
	}

	async function look() {
		try {
			changes = await rpc.deploy_changes({ sessionId: session });
		} catch (e) {
			unread = errMessage(e);
		}
	}

	onMount(() => {
		deploy.watched = true;
		void look();
		return () => (deploy.watched = false);
	});
</script>

<Modal
	open
	title="Push {app.target.app}"
	maxWidth={520}
	labelledBy="push-title"
	dismissable
	{onclose}
>
	<!-- One size from the files to how it ended. -->
	<div class="content">
		{#if run}
			{#if run.commit}
				<div class="note">
					<code title={run.commit.id}>{shortCommit(run.commit.id)}</code>
					{run.commit.subject ?? ''}
				</div>
			{/if}
			{#if run.state === 'failed' || run.state === 'refused'}
				<div class="error" role="alert">{run.error}</div>
				{#if run.logTail}<pre data-testid="push-log" {@attach toEnd}>{run.logTail}</pre>{/if}
			{:else}
				<div class="note" role="status">
					{#if run.state === 'running'}
						Pushing, then waiting for the preview…
					{:else if run.state === 'ask'}
						This push {run.question}. It's committed, but not pushed yet.
					{:else if run.state === 'waiting'}
						It's pushed, and the preview is still updating. {run.error ?? ''}
					{:else if run.fresh}
						The preview has it.
					{:else}
						There was nothing new to push.
					{/if}
				</div>
			{/if}
		{:else if unread}
			<div class="error" role="alert">{unread}</div>
		{:else if !changes}
			<div class="note" role="status">Looking for changes…</div>
		{:else}
			{#if changes.blocked}
				<div class="error" role="alert">{changes.blocked}</div>
			{:else if files.length > 0}
				<input
					class="message"
					aria-label="Commit message"
					placeholder="What changed?"
					bind:value={message}
					onkeydown={(e) => {
						if (e.key === 'Enter' && !e.isComposing) push();
					}}
				/>
			{/if}
			{#if waiting}
				<div class="note" data-testid="push-commits">
					{app.unpushed ? `${commits} on ${app.target.branch} will be pushed too.` : ''}
					{app.preview ? '' : "It's the app's first push."}
				</div>
			{/if}
			<ul class="files" data-testid="push-files">
				{#each files as file (file.path)}
					<li>
						<label title={file.path}>
							<input
								type="checkbox"
								checked={!file.refused && !left[file.path]}
								disabled={!!file.refused || !!changes.blocked}
								onchange={(e) => (left[file.path] = !e.currentTarget.checked)}
							/>
							<span class="path">{file.path}</span>
							{#if file.refused}<span class="refused">{file.refused}</span>{/if}
						</label>
					</li>
				{:else}
					<li class="note">No uncommitted changes.</li>
				{/each}
			</ul>
		{/if}
	</div>

	<div class="actions">
		{#if !run}
			<button class="btn" onclick={onclose}>Cancel</button>
			<button class="btn btn-primary" disabled={!ready} onclick={push}>Push</button>
		{:else if run.state === 'ask'}
			<button class="btn" onclick={onclose}>Don't push</button>
			<button
				class="btn btn-primary"
				onclick={() => run.commit && void deploy.push({ agreed: run.commit.id })}
			>
				Push anyway
			</button>
		{:else}
			<button class="btn" onclick={onclose}>Close</button>
			{#if run.state === 'failed'}
				<button class="btn btn-primary" onclick={onfix}>Ask the agent to fix it</button>
			{:else if run.state === 'done' && app.target.previewUrl}
				<button
					class="btn btn-primary"
					onclick={() => app.target.previewUrl && openInBrowser(app.target.previewUrl)}
				>
					Open preview
				</button>
			{/if}
		{/if}
	</div>
</Modal>

<style>
	.content {
		display: flex;
		flex-direction: column;
		height: 17rem;
		overflow-y: auto;
	}

	.message {
		flex: none;
		margin: 0 0 10px;
		padding: 6px 8px;
		font-size: 0.85rem;
		border: 1px solid var(--border);
		border-radius: 6px;
		background: var(--bg-secondary);
		color: var(--text-primary);
	}

	.note {
		margin: 0 0 10px;
		font-size: 0.82rem;
		color: var(--text-secondary);
		overflow-wrap: anywhere;
	}

	.files {
		flex: 1;
		min-height: 5rem;
		margin: 0 0 10px;
		padding: 0;
		overflow: auto;
		list-style: none;
		font-size: 0.82rem;
	}

	.files label {
		display: flex;
		align-items: baseline;
		gap: 6px;
		padding: 2px 0;
	}

	.path {
		min-width: 0;
		overflow-wrap: anywhere;
	}

	.refused {
		flex: none;
		color: var(--error-text, #d73a49);
	}

	.error {
		margin: 0 0 10px;
		font-size: 0.82rem;
		color: var(--error-text, #d73a49);
		overflow-wrap: anywhere;
	}

	pre {
		flex: 1;
		min-height: 5rem;
		margin: 0 0 10px;
		padding: 8px;
		overflow: auto;
		font-size: 0.74rem;
		white-space: pre-wrap;
		overflow-wrap: anywhere;
		border: 1px solid var(--border);
		border-radius: 6px;
		background: var(--bg-secondary);
	}

	.actions {
		display: flex;
		justify-content: flex-end;
		gap: 8px;
	}
</style>
