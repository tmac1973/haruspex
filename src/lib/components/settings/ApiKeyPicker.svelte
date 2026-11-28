<script lang="ts">
	/**
	 * Reusable dropdown for selecting a named API key from the Settings key
	 * store, used wherever a form needs a key (inference, OpenRouter, jobs,
	 * image, video, music, upscaler, speech, search). Its last option,
	 * "New key…", adds a key through `NewApiKeyDialog` and selects it; the
	 * link under it opens Settings → API keys, where keys are managed. Inside
	 * a dialog (a session's or a chain stage's model) the link is left out:
	 * the Settings overlay sits below dialogs, so it would open out of sight.
	 */
	import { onMount } from 'svelte';
	import { getApiKeys, type StoredApiKey } from '#lib/stores/settings.ts';
	import { openSettings } from '#lib/stores/settingsNav.svelte.ts';
	import { portal } from '#lib/actions/portal.ts';
	import NewApiKeyDialog from '#lib/components/settings/NewApiKeyDialog.svelte';

	interface Props {
		/** Currently selected key id, or null for "no key". */
		selectedId: string | null;
		/** Callback when the user picks a key (or null for "None"). */
		onSelect: (id: string | null) => void;
	}

	let { selectedId, onSelect }: Props = $props();

	/** The option that opens the dialog instead of selecting anything. */
	const NEW = '__new__';

	let keys = $state<StoredApiKey[]>(getApiKeys());
	let adding = $state(false);
	let root = $state<HTMLDivElement | undefined>();
	let inDialog = $state(false);

	onMount(() => {
		inDialog = root?.closest('[role="dialog"]') != null;
	});

	function onChange(e: Event) {
		const select = e.currentTarget as HTMLSelectElement;
		if (select.value === NEW) {
			// The selection stays as it was until a key is saved.
			select.value = selectedId ?? '';
			adding = true;
			return;
		}
		onSelect(select.value || null);
	}

	function onSaved(id: string) {
		adding = false;
		keys = getApiKeys();
		onSelect(id);
	}
</script>

<div class="picker" bind:this={root}>
	<div class="picker-row">
		<select value={selectedId ?? ''} onchange={onChange} onfocus={() => (keys = getApiKeys())}>
			<option value="">No API key</option>
			{#each keys as k (k.id)}
				<option value={k.id}>{k.name}</option>
			{/each}
			<option value={NEW}>New key…</option>
		</select>
	</div>
	{#if !inDialog}
		<button type="button" class="manage" onclick={() => openSettings('apiKeys')}>
			Manage in Settings → API keys
		</button>
	{/if}
</div>

{#if adding}
	<div use:portal>
		<NewApiKeyDialog open onsave={onSaved} oncancel={() => (adding = false)} />
	</div>
{/if}

<style>
	.picker {
		display: flex;
		flex-direction: column;
		align-items: flex-start;
		gap: 2px;
	}

	.picker-row {
		display: flex;
		gap: 6px;
		align-items: center;
		align-self: stretch;
	}

	.picker-row select {
		flex: 1;
		padding: 6px 10px;
		border: 1px solid var(--border);
		border-radius: 6px;
		background: var(--bg-primary);
		color: var(--text-primary);
		font-size: 0.82rem;
	}

	.manage {
		background: none;
		border: none;
		padding: 0;
		color: var(--accent);
		cursor: pointer;
		font: inherit;
		font-size: 0.75rem;
	}

	.manage:hover {
		text-decoration: underline;
	}
</style>
