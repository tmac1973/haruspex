<script lang="ts">
	/**
	 * A small dialog that adds a named key to the API key store (Settings →
	 * API keys) without leaving the form a key picker sits in. `onsave` gets
	 * the new key's id; `oncancel` adds nothing.
	 *
	 * Escape is handled here and stopped, so a dialog opened from inside
	 * another dismissable modal (a job's model fields) closes only itself.
	 */
	import Modal from '#lib/components/Modal.svelte';
	import { addStoredApiKey, apiKeyValueWarning } from '#lib/stores/apiKeySecrets.ts';

	interface Props {
		open: boolean;
		onsave: (id: string) => void;
		oncancel: () => void;
	}

	let { open, onsave, oncancel }: Props = $props();

	let name = $state('');
	let value = $state('');
	/** Save was pressed with no key; said under the field until one is typed. */
	let missing = $state(false);
	let saving = $state(false);
	const warning = $derived(apiKeyValueWarning(value));

	function reset() {
		name = '';
		value = '';
		missing = false;
		saving = false;
	}

	function cancel() {
		if (saving) return;
		reset();
		oncancel();
	}

	async function save() {
		const key = value.trim();
		if (!key) {
			missing = true;
			return;
		}
		saving = true;
		try {
			const id = await addStoredApiKey(name.trim() || 'Untitled', key);
			reset();
			onsave(id);
		} finally {
			saving = false;
		}
	}

	function onkeydown(e: KeyboardEvent) {
		if (e.key === 'Escape') {
			e.preventDefault();
			e.stopPropagation();
			cancel();
		} else if (e.key === 'Enter' && e.target instanceof HTMLInputElement) {
			e.preventDefault();
			void save();
		}
	}
</script>

<Modal {open} maxWidth={420} title="New API key" labelledBy="new-api-key-title" onclose={cancel}>
	<!-- svelte-ignore a11y_no_static_element_interactions -->
	<div class="form" {onkeydown}>
		<label>
			<span>Name</span>
			<!-- svelte-ignore a11y_autofocus -->
			<input
				type="text"
				bind:value={name}
				placeholder="e.g. OpenRouter"
				autofocus
				disabled={saving}
			/>
		</label>
		<label>
			<span>Key</span>
			<input
				type="password"
				bind:value
				oninput={() => (missing = false)}
				placeholder="Key value"
				disabled={saving}
			/>
		</label>
		{#if missing}
			<p class="key-warning" role="alert">Enter a key.</p>
		{:else if warning}
			<p class="key-warning" role="alert">{warning}</p>
		{/if}
		<div class="actions">
			<button type="button" class="btn" onclick={cancel} disabled={saving}>Cancel</button>
			<button type="button" class="btn btn-primary" onclick={save} disabled={saving}>
				{saving ? 'Saving…' : 'Save'}
			</button>
		</div>
	</div>
</Modal>

<style>
	.form {
		display: flex;
		flex-direction: column;
		gap: 10px;
		padding-top: 8px;
	}

	label {
		display: grid;
		grid-template-columns: 3.5rem 1fr;
		align-items: center;
		gap: 0.5rem;
	}

	label span {
		color: var(--text-secondary);
		font-size: 0.85rem;
	}

	input {
		padding: 6px 10px;
		border: 1px solid var(--border);
		border-radius: 6px;
		background: var(--bg-primary);
		color: var(--text-primary);
		font-size: 0.82rem;
	}

	.key-warning {
		margin: 0 0 0 4rem;
		font-size: 0.8rem;
		color: var(--error-text, #c97);
	}

	.actions {
		display: flex;
		justify-content: flex-end;
		gap: 0.5rem;
		margin-top: 4px;
	}
</style>
