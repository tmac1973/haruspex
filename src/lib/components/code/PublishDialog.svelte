<script lang="ts">
	/**
	 * Putting the preview live: which commit goes, which one it replaces and
	 * what stays behind, then how far it is and how it ended. It publishes the
	 * commit it shows, whatever is pushed meanwhile, and closing it stops
	 * nothing.
	 */
	import { onMount } from 'svelte';
	import Modal from '#lib/components/Modal.svelte';
	import { leftOut, shortCommit, type SessionDeploy } from '#lib/code/sessionDeploy.svelte.ts';
	import type { DeployCommit } from '#lib/ipc/gen/DeployCommit.ts';
	import type { DeployState } from '#lib/ipc/gen/DeployState.ts';
	import { openInBrowser } from '#lib/utils/openInBrowser.ts';

	let {
		deploy,
		app,
		onclose,
		onfix
	}: {
		deploy: SessionDeploy;
		/** How it stood when the dialog opened. */
		app: DeployState;
		onclose: () => void;
		/** Hand the failure to the agent. */
		onfix: () => void;
	} = $props();

	const run = $derived(deploy.publishing);
	const commit = $derived(run?.commit ?? app.preview);
	const behind = $derived(leftOut(app));

	/** A log's end says what failed. */
	function toEnd(log: HTMLElement) {
		log.scrollTop = log.scrollHeight;
	}

	onMount(() => {
		deploy.watched = true;
		return () => (deploy.watched = false);
	});
</script>

{#snippet row(label: string, c: DeployCommit | null, none: string)}
	<dt>{label}</dt>
	<dd>
		{#if c}
			<code title={c.id}>{shortCommit(c.id)}</code>
			{#if c.subject}<span class="subject">{c.subject}</span>{/if}
		{:else}
			{none}
		{/if}
	</dd>
{/snippet}

<Modal
	open
	title="Publish {app.target.app}"
	maxWidth={520}
	labelledBy="publish-title"
	dismissable
	{onclose}
>
	<!-- One size from the question to how it ended. -->
	<div class="content">
		{#if !run}
			<dl>
				{@render row('Publish', commit, '')}
				{@render row('Live now', app.live, 'Nothing yet')}
				<dt>Address</dt>
				<dd>{app.target.liveUrl ?? 'Not known'}</dd>
			</dl>
			{#if behind.length > 0}
				<div class="behind" data-testid="publish-left-out">
					Not included:
					<ul>
						{#each behind as line (line)}<li>{line}</li>{/each}
					</ul>
				</div>
			{/if}
		{:else}
			<dl>{@render row('Commit', commit, '')}</dl>
			{#if run.state === 'failed'}
				<div class="error" role="alert">{run.error}</div>
				{#if run.logTail}<pre data-testid="publish-log" {@attach toEnd}>{run.logTail}</pre>{/if}
				<div class="note">The live site didn't change.</div>
			{:else}
				<div class="note" role="status">
					{#if run.state === 'done'}
						It's live at {run.liveUrl ?? 'its address'}.
					{:else if run.state === 'cancelled'}
						Cancelled. The live site didn't change.
					{:else if run.state === 'stopping'}
						Stopping…
					{:else}
						{run.step ? `${run.step.replaceAll('_', ' ')}…` : 'Starting…'}
					{/if}
				</div>
			{/if}
		{/if}
	</div>

	<div class="actions">
		{#if !run}
			<button class="btn" onclick={onclose}>Cancel</button>
			<button
				class="btn btn-primary"
				disabled={!commit}
				onclick={() => commit && void deploy.publish(commit)}
			>
				Publish
			</button>
		{:else if deploy.busy}
			<button
				class="btn"
				disabled={run.state === 'stopping'}
				onclick={() => void deploy.cancelPublish()}
			>
				Cancel publishing
			</button>
			<button class="btn" onclick={onclose}>Close</button>
		{:else}
			<button class="btn" onclick={onclose}>Close</button>
			{#if run.state === 'failed'}
				<button class="btn btn-primary" onclick={onfix}>Ask the agent to fix it</button>
			{:else if run.state === 'done' && run.liveUrl}
				<button class="btn btn-primary" onclick={() => run.liveUrl && openInBrowser(run.liveUrl)}>
					Open live
				</button>
			{/if}
		{/if}
	</div>
</Modal>

<style>
	.content {
		display: flex;
		flex-direction: column;
		height: 13rem;
		overflow-y: auto;
	}

	dl {
		align-items: baseline;
		display: grid;
		grid-template-columns: auto 1fr;
		gap: 6px 14px;
		margin: 0 0 12px;
		font-size: 0.85rem;
	}

	dt {
		color: var(--text-secondary);
	}

	dd {
		margin: 0;
		min-width: 0;
		overflow-wrap: anywhere;
	}

	.subject {
		margin-left: 6px;
	}

	.behind,
	.note {
		margin: 0 0 12px;
		font-size: 0.82rem;
		color: var(--text-secondary);
		overflow-wrap: anywhere;
	}

	.behind ul {
		margin: 4px 0 0;
		padding-left: 18px;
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
