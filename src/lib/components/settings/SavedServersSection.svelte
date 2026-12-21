<script lang="ts">
	/**
	 * Settings → Inference → Saved servers: each remote server Haruspex has
	 * used, with its name and key, and under it each model's saved context
	 * size, where that size came from, and how the model reasons. OpenRouter's hidden entry is not
	 * listed. Like the backend form above it, this commits a whole config
	 * through `onConfigChange`, so the two never overwrite each other's edits.
	 */
	import { getApiKeys, type InferenceBackendConfig } from '#lib/stores/settings.ts';
	import type { SavedModelFacts, SavedServer } from '#lib/stores/settings.ts';
	import {
		listServers,
		serverKey,
		serverLabel,
		withFacts,
		withoutModel,
		withoutServer,
		withServerKey,
		withServerName
	} from '#lib/stores/savedServers.ts';
	import { modelEffortLevels } from '#lib/inference/modelEffortLevels.ts';
	import { choiceOf, choiceOptions, reasoningOfChoice } from '#lib/inference/modelReasoning.ts';
	import ApiKeyPicker from '#lib/components/settings/ApiKeyPicker.svelte';
	import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';

	interface Props {
		config: InferenceBackendConfig;
		onConfigChange: (next: InferenceBackendConfig) => void;
	}

	let { config, onConfigChange }: Props = $props();

	const servers = $derived(listServers(config));
	const activeKey = $derived(serverKey(config.remoteBaseUrl));

	/** The server whose name and key are open for editing. */
	let editing = $state<string | null>(null);
	/** The server awaiting Remove confirmation. */
	let pendingRemove = $state<SavedServer | null>(null);

	function keyName(id: string | null): string {
		if (!id) return 'No key';
		return getApiKeys().find((k) => k.id === id)?.name ?? 'Deleted key';
	}

	function models(s: SavedServer): [string, SavedModelFacts][] {
		return Object.entries(s.models).sort(([a], [b]) => a.localeCompare(b));
	}

	function sourceLabel(f: SavedModelFacts): string {
		if (f.contextSize === null) return 'Not set';
		return f.contextSource === 'manual' ? 'Typed' : 'Probed';
	}

	function onSize(s: SavedServer, modelId: string, input: HTMLInputElement) {
		const parsed = parseInt(input.value, 10);
		const size = !Number.isNaN(parsed) && parsed > 0 ? parsed : null;
		onConfigChange(withFacts(config, s.url, modelId, { contextSize: size }, 'manual'));
	}

	function onReasoning(s: SavedServer, modelId: string, value: string) {
		onConfigChange(withFacts(config, s.url, modelId, reasoningOfChoice(value), 'manual'));
	}

	function onName(s: SavedServer, name: string) {
		if (name.trim() !== s.name) onConfigChange(withServerName(config, s.url, name));
	}

	/** Make `modelId` on `s` the active server and model. */
	function use(s: SavedServer, modelId: string) {
		onConfigChange({ ...config, remoteBaseUrl: s.url, remoteModelId: modelId });
	}

	function confirmRemove() {
		const s = pendingRemove;
		pendingRemove = null;
		if (!s) return;
		const next = withoutServer(config, s.url);
		// The active server can go too; the form then shows an empty Server URL.
		const active = serverKey(s.url) === activeKey;
		onConfigChange(active ? { ...next, remoteBaseUrl: '' } : next);
		if (editing === s.url) editing = null;
	}
</script>

<section class="settings-section">
	<h2>Saved servers</h2>
	<p class="hint">Servers you have used, with what each model reported or you entered.</p>

	{#if servers.length === 0}
		<p class="empty">None yet. A server is saved when Probe connection reaches it.</p>
	{/if}

	{#each servers as s (s.url)}
		{@const list = models(s)}
		<div class="server" data-url={s.url}>
			<div class="server-head">
				<span class="label">{serverLabel(s)}</span>
				{#if serverKey(s.url) === activeKey}<span class="tag">Active</span>{/if}
				<code class="url">{s.url}</code>
				<span class="key">{keyName(s.apiKeyId)}</span>
				<button
					class="btn btn-small"
					aria-label="Edit {serverLabel(s)}"
					aria-expanded={editing === s.url}
					onclick={() => (editing = editing === s.url ? null : s.url)}
				>
					{editing === s.url ? 'Done' : 'Edit'}
				</button>
				<button
					class="btn btn-danger btn-small"
					aria-label="Remove {serverLabel(s)}"
					onclick={() => (pendingRemove = s)}
				>
					Remove
				</button>
			</div>

			{#if editing === s.url}
				<div class="edit-row">
					<input
						type="text"
						aria-label="Server name"
						placeholder={serverLabel({ ...s, name: '' })}
						value={s.name}
						onchange={(e) => onName(s, e.currentTarget.value)}
					/>
					<ApiKeyPicker
						selectedId={s.apiKeyId}
						onSelect={(id) => onConfigChange(withServerKey(config, s.url, id))}
					/>
				</div>
			{/if}

			{#if list.length === 0}
				<p class="empty">No models yet. Pick this server above and press Probe connection.</p>
			{:else}
				<div class="models">
					{#each list as [id, f] (id)}
						{@const active = serverKey(s.url) === activeKey && id === config.remoteModelId}
						{@const choice = choiceOf(f)}
						<div class="model-row">
							<div class="model-head">
								<span class="model-id" title={id}>{id}</span>
								{#if active}<span class="tag">Active</span>{/if}
								{#if f.vision === true}<span class="tag">Vision</span>{/if}
							</div>
							<div class="model-controls">
								<input
									type="number"
									min="512"
									step="512"
									aria-label="Context size for {id}"
									placeholder="Context size"
									value={f.contextSize ?? ''}
									onchange={(e) => onSize(s, id, e.currentTarget)}
									onkeydown={(e) => {
										if (e.key === 'Enter') e.currentTarget.blur();
									}}
								/>
								<span
									class="source"
									title="Probed: the server reported it. Typed: you entered it, and only a pressed Probe connection replaces it."
								>
									{sourceLabel(f)}
								</span>
								<select
									class="reasoning"
									aria-label="Reasoning for {id}"
									title="How this model reasons. Model defaults follows Settings → Inference → Model defaults; a job, Code session or Think toggle can still choose for itself."
									value={choice}
									onchange={(e) => onReasoning(s, id, e.currentTarget.value)}
								>
									{#each choiceOptions(modelEffortLevels(id, f.reasoningCaps), choice) as o (o.value)}
										<option value={o.value}>{o.label}</option>
									{/each}
								</select>
								<!-- Hidden, not dropped, on the active model so Forget lines up. -->
								<button
									class="btn btn-small use"
									style:visibility={active ? 'hidden' : null}
									aria-label="Use {id} on {serverLabel(s)}"
									title="Make this the active server and model."
									onclick={() => use(s, id)}
								>
									Use
								</button>
								<button
									class="btn btn-small"
									aria-label="Forget {id}"
									onclick={() => onConfigChange(withoutModel(config, s.url, id))}
								>
									Forget
								</button>
							</div>
						</div>
					{/each}
				</div>
			{/if}
		</div>
	{/each}
</section>

<ConfirmDialog
	open={pendingRemove !== null}
	title="Remove saved server?"
	message={pendingRemove
		? `${serverLabel(pendingRemove)} and the sizes saved for its models will be removed. Jobs that name it keep their own settings.`
		: ''}
	confirmLabel="Remove"
	onconfirm={confirmRemove}
	oncancel={() => (pendingRemove = null)}
/>

<style>
	.empty {
		font-size: 0.82rem;
		color: var(--text-secondary);
		font-style: italic;
		margin: 0;
	}

	.server .empty {
		margin-top: 8px;
	}

	.server {
		border: 1px solid var(--border);
		border-radius: 8px;
		padding: 10px 12px;
		margin-bottom: 10px;
		background: var(--bg-raised);
	}

	.server-head,
	.edit-row,
	.model-head,
	.model-controls {
		display: flex;
		align-items: center;
		gap: 8px;
		flex-wrap: wrap;
	}

	.label {
		font-weight: 600;
		font-size: 0.88rem;
	}

	.url {
		font-size: 0.78rem;
		color: var(--text-secondary);
		flex: 1;
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.key,
	.source {
		font-size: 0.78rem;
		color: var(--text-secondary);
	}

	.source {
		min-width: 4.5em;
	}

	.tag {
		font-size: 0.68rem;
		font-weight: 500;
		text-transform: uppercase;
		letter-spacing: 0.03em;
		color: var(--text-secondary);
		border: 1px solid var(--border);
		border-radius: 4px;
		padding: 1px 6px;
	}

	.edit-row {
		margin-top: 8px;
	}

	.edit-row input {
		flex: 1;
		min-width: 10em;
	}

	.models {
		display: flex;
		flex-direction: column;
		margin-top: 8px;
		border-top: 1px solid var(--border);
	}

	/* Name and tags on one line, the controls below in the same columns on
	   every row, so a long ID never squeezes them. */
	.model-row {
		display: flex;
		flex-direction: column;
		gap: 4px;
		padding: 8px 0;
	}

	.model-row + .model-row {
		border-top: 1px solid color-mix(in srgb, var(--border) 50%, transparent);
	}

	.model-id {
		min-width: 0;
		font-size: 0.82rem;
		font-weight: 500;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.model-controls input,
	.model-controls .reasoning {
		width: 9em;
	}

	/* Use and Forget sit at the row's end. */
	.model-controls .use {
		margin-left: auto;
	}
</style>
